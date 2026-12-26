use std::ops::Range;

use sage_core::limits::DIFF_SIDE_BYTES_MAX;

const HUNKS_MAX: usize = 1024;

pub(super) enum PatchError {
    Invalid,
    Oversized,
}

use PatchError::{Invalid, Oversized};

#[derive(Default)]
pub(super) struct Patch {
    pub additions: u64,
    pub deletions: u64,
    old: Side,
    new: Side,
}

#[derive(Default)]
struct Side {
    text: String,
    hunks: Vec<(usize, Range<usize>)>,
    start: usize,
    end: usize,
    remaining: usize,
    offset: usize,
}

impl Side {
    fn begin(&mut self, (start, lines): (usize, usize)) -> Result<(), PatchError> {
        self.start = start;
        self.end = start.checked_add(lines).ok_or(Invalid)?;
        self.remaining = lines;
        self.offset = self.text.len();
        Ok(())
    }

    fn take(&mut self, line: &str) -> Result<(), PatchError> {
        self.remaining = self.remaining.checked_sub(1).ok_or(Invalid)?;
        append(&mut self.text, line)
    }

    fn strip_newline(&mut self) -> Result<(), PatchError> {
        self.text
            .pop()
            .filter(|last| *last == '\n')
            .ok_or(Invalid)?;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), PatchError> {
        let lines = self.text[self.offset..].split_inclusive('\n').count();
        if self.remaining != 0 || lines != self.end - self.start {
            return Err(Invalid);
        }
        self.hunks.push((self.start, self.offset..self.text.len()));
        Ok(())
    }
}

pub(super) fn raw_content(content: &str, created: bool) -> Result<Patch, PatchError> {
    if content.len() > DIFF_SIDE_BYTES_MAX {
        return Err(Oversized);
    }
    let lines = content.lines().count() as u64;
    let mut patch = Patch::default();
    if created {
        patch.additions = lines;
        patch.new.text = content.to_owned();
    } else {
        patch.deletions = lines;
        patch.old.text = content.to_owned();
    }
    Ok(patch)
}

pub(super) fn decode(diff: &str) -> Result<Patch, PatchError> {
    if diff.len() > DIFF_SIDE_BYTES_MAX * 2 {
        return Err(Oversized);
    }
    let mut patch = Patch::default();
    let mut seen_hunk = false;
    let mut previous = None;
    for line in diff.split_inclusive('\n') {
        let record = line.trim_end_matches(['\r', '\n']);
        if record.starts_with("@@ ") {
            if seen_hunk {
                patch.finish_hunk()?;
            }
            patch.begin_hunk(record)?;
            seen_hunk = true;
            previous = None;
            continue;
        }
        if !seen_hunk {
            let is_heading = [
                "diff --git ",
                "index ",
                "--- ",
                "+++ ",
                "new file mode ",
                "deleted file mode ",
            ]
            .iter()
            .any(|heading| record.starts_with(heading));
            if is_heading {
                continue;
            }
            return Err(Invalid);
        }
        if record == "\\ No newline at end of file" {
            let kind = previous.take().ok_or(Invalid)?;
            if kind != b'+' {
                patch.old.strip_newline()?;
            }
            if kind != b'-' {
                patch.new.strip_newline()?;
            }
            continue;
        }
        let kind = *line.as_bytes().first().ok_or(Invalid)?;
        let text = line.get(1..).ok_or(Invalid)?;
        match kind {
            b'-' => {
                patch.old.take(text)?;
                patch.deletions += 1;
            }
            b'+' => {
                patch.new.take(text)?;
                patch.additions += 1;
            }
            b' ' => {
                patch.old.take(text)?;
                patch.new.take(text)?;
            }
            _ => return Err(Invalid),
        }
        previous = Some(kind);
    }
    if !seen_hunk {
        return Err(Invalid);
    }
    patch.finish_hunk()?;
    Ok(patch)
}

impl Patch {
    fn begin_hunk(&mut self, header: &str) -> Result<(), PatchError> {
        let mut parts = header.split_whitespace().skip(1);
        let old = range(parts.next(), '-')?;
        let new = range(parts.next(), '+')?;
        let gap = |side: &Side, start: usize| start.checked_sub(side.end).ok_or(Invalid);
        if parts.next() != Some("@@") || gap(&self.old, old.0)? != gap(&self.new, new.0)? {
            return Err(Invalid);
        }
        self.old.begin(old)?;
        self.new.begin(new)
    }

    fn finish_hunk(&mut self) -> Result<(), PatchError> {
        self.old.finish()?;
        self.new.finish()?;
        if self.old.hunks.len() > HUNKS_MAX {
            return Err(Oversized);
        }
        Ok(())
    }

    pub(super) fn needs_context(&self) -> bool {
        self.old.hunks.len() > 1
    }

    pub(super) fn saved_sides(
        &self,
        context: Option<&str>,
    ) -> Result<(String, String), PatchError> {
        if !self.needs_context() {
            return Ok((self.old.text.clone(), self.new.text.clone()));
        }
        let context = context.ok_or(Invalid)?;
        if context.len() > DIFF_SIDE_BYTES_MAX {
            return Err(Oversized);
        }
        let undone = replace_hunks(context, &self.new, &self.old);
        if let Ok(old_text) = undone {
            return Ok((old_text, context.to_owned()));
        }
        match replace_hunks(context, &self.old, &self.new) {
            Ok(new_text) => Ok((context.to_owned(), new_text)),
            Err(Invalid) if matches!(undone, Err(Oversized)) => Err(Oversized),
            Err(error) => Err(error),
        }
    }
}

fn replace_hunks(context: &str, from: &Side, to: &Side) -> Result<String, PatchError> {
    let mut lines = context.split_inclusive('\n').peekable();
    let mut cursor = 0;
    let mut offset = 0;
    let mut result = String::new();
    for ((start, source), (_, replacement)) in from.hunks.iter().zip(&to.hunks) {
        let source = &from.text[source.clone()];
        let replacement = &to.text[replacement.clone()];
        let gap_start = offset;
        for _ in 0..start.checked_sub(cursor).ok_or(Invalid)? {
            offset += lines.next().ok_or(Invalid)?.len();
        }
        append(&mut result, &context[gap_start..offset])?;
        cursor = *start;
        for expected in source.split_inclusive('\n') {
            if lines.next() != Some(expected) {
                return Err(Invalid);
            }
            cursor += 1;
        }
        offset += source.len();
        if !replacement.is_empty()
            && (!result.is_empty() && !result.ends_with('\n')
                || !replacement.ends_with('\n') && lines.peek().is_some())
        {
            return Err(Invalid);
        }
        append(&mut result, replacement)?;
    }
    append(&mut result, &context[offset..])?;
    Ok(result)
}

fn append(side: &mut String, text: &str) -> Result<(), PatchError> {
    if text.len() > DIFF_SIDE_BYTES_MAX.saturating_sub(side.len()) {
        return Err(Oversized);
    }
    side.push_str(text);
    Ok(())
}

fn range(part: Option<&str>, prefix: char) -> Result<(usize, usize), PatchError> {
    let text = part
        .and_then(|part| part.strip_prefix(prefix))
        .ok_or(Invalid)?;
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    let number = |value: &str| {
        if !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Invalid);
        }
        value.parse::<usize>().map_err(|_| Invalid)
    };
    let (start, count) = (number(start)?, number(count)?);
    if count == 0 {
        return Ok((start, count));
    }
    Ok((start.checked_sub(1).ok_or(Invalid)?, count))
}
