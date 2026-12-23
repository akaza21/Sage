//! Reads `git diff --raw -p -z --unified=0` for one file as bytes, so a block
//! can be applied without losing line endings or text that is not UTF-8.

use std::ops::Range;

use sage_core::error::{AppError, AppResult};

#[derive(Debug)]
pub(crate) struct RawPatch {
    pub(crate) old_mode: String,
    pub(crate) new_mode: String,
    pub(crate) old_oid: String,
    pub(crate) new_oid: String,
    pub(crate) status: u8,
    pub(crate) blocks: Vec<Block>,
}

impl RawPatch {
    /// The changed file as Git read it, built from the unchanged one in one pass.
    pub(crate) fn changed_content(&self, original: &[u8]) -> Option<Vec<u8>> {
        let mut content = Vec::with_capacity(original.len());
        let mut rest = original;
        let mut line = 0;
        for Block { old, new } in &self.blocks {
            let first = old.first_line()?;
            let kept = line_offset(rest, first.checked_sub(line)?)?;
            content.extend_from_slice(&rest[..kept]);
            rest = rest[kept..].strip_prefix(old.text.as_slice())?;
            content.extend_from_slice(&new.text);
            line = first + old.count;
        }
        content.extend_from_slice(rest);
        Some(content)
    }
}

#[derive(Debug)]
pub(crate) struct Block {
    pub(crate) old: Side,
    pub(crate) new: Side,
}

/// `start` counts from 1. With no lines, the place is just after line `start`.
#[derive(Debug, Default)]
pub(crate) struct Side {
    start: usize,
    count: usize,
    pub(crate) text: Vec<u8>,
}

impl Side {
    fn first_line(&self) -> Option<usize> {
        self.start.checked_sub(usize::from(self.count > 0))
    }

    pub(crate) fn range(&self, content: &[u8]) -> Option<Range<usize>> {
        let start = line_offset(content, self.first_line()?)?;
        let end = start + line_offset(&content[start..], self.count)?;
        Some(start..end)
    }

    pub(crate) fn replaced(&self, content: &[u8], text: &[u8]) -> Option<Vec<u8>> {
        let range = self.range(content)?;
        (content[range.clone()] == self.text).then(|| splice(content, range, text))
    }
}

pub(crate) fn splice(content: &[u8], range: Range<usize>, text: &[u8]) -> Vec<u8> {
    [&content[..range.start], text, &content[range.end..]].concat()
}

fn line_offset(content: &[u8], lines: usize) -> Option<usize> {
    if lines == 0 {
        return Some(0);
    }
    let mut parts = content.split_inclusive(|byte| *byte == b'\n');
    let mut offset = 0;
    for _ in 0..lines {
        offset += parts.next()?.len();
    }
    Some(offset)
}

fn malformed() -> AppError {
    AppError::Git("Git returned an unreadable diff".into())
}

/// `None` when the file has no change.
pub(crate) fn parse(output: &[u8]) -> AppResult<Option<RawPatch>> {
    if output.is_empty() {
        return Ok(None);
    }
    let separator = output
        .windows(2)
        .position(|pair| pair == [0, 0])
        .ok_or_else(malformed)?;
    let mut records = output[..separator].split(|byte| *byte == 0);
    let raw = records
        .next()
        .and_then(|raw| std::str::from_utf8(raw).ok()?.strip_prefix(':'))
        .ok_or_else(malformed)?;
    let [old_mode, new_mode, old_oid, new_oid, status] = raw.split(' ').collect::<Vec<_>>()[..]
    else {
        return Err(malformed());
    };
    let status = *status.as_bytes().first().ok_or_else(malformed)?;
    let paths = 1 + usize::from(matches!(status, b'R' | b'C'));
    if records.count() != paths {
        return Err(AppError::InvalidRequest(
            "Changes in a folder have no single block to use".into(),
        ));
    }
    Ok(Some(RawPatch {
        old_mode: old_mode.into(),
        new_mode: new_mode.into(),
        old_oid: old_oid.into(),
        new_oid: new_oid.into(),
        status,
        blocks: parse_blocks(&output[separator + 2..])?,
    }))
}

fn parse_blocks(patch: &[u8]) -> AppResult<Vec<Block>> {
    let mut lines = patch
        .split_inclusive(|byte| *byte == b'\n')
        .skip_while(|line| !line.starts_with(b"@@ "))
        .peekable();
    let mut blocks = Vec::new();
    while let Some(header) = lines.next() {
        let (mut old, mut new) = parse_header(header).ok_or_else(malformed)?;
        for (side, sign) in [(&mut old, b'-'), (&mut new, b'+')] {
            for _ in 0..side.count {
                let line = lines
                    .next()
                    .and_then(|line| line.strip_prefix(&[sign]))
                    .ok_or_else(malformed)?;
                side.text.extend_from_slice(line);
            }
            if lines.next_if(|line| line.starts_with(b"\\")).is_some() {
                side.text.pop();
            }
        }
        blocks.push(Block { old, new });
    }
    Ok(blocks)
}

fn parse_header(header: &[u8]) -> Option<(Side, Side)> {
    let mut parts = header.strip_prefix(b"@@ ")?.split(|byte| *byte == b' ');
    Some((
        parse_side(parts.next()?.strip_prefix(b"-")?)?,
        parse_side(parts.next()?.strip_prefix(b"+")?)?,
    ))
}

fn parse_side(range: &[u8]) -> Option<Side> {
    let range = std::str::from_utf8(range).ok()?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    Some(Side {
        start: start.parse().ok()?,
        count: count.parse().ok()?,
        text: Vec::new(),
    })
}
