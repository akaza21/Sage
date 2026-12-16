//! Low-level CDP wire helpers: top-level JSON `"id"` parsing for oversized replies (`BB18`)
//! and volatile byte wiping for sensitive credential frames.

use std::sync::atomic::{Ordering, compiler_fence};

pub(super) fn wipe_bytes(bytes: &mut [u8]) {
    for b in bytes {
        // SAFETY: Each reference points to valid initialized memory inside `bytes`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub(super) fn wipe_string(s: &mut String) {
    // SAFETY: Writing zero bytes preserves UTF-8 validity (ASCII NUL) before clearing.
    unsafe { wipe_bytes(s.as_bytes_mut()) };
    s.clear();
}

/// Parses a top-level unsigned `"id"` field from a truncated JSON object prefix (`BB18`),
/// ignoring nested `"id"` keys inside `"params"` or strings.
pub fn extract_top_level_cdp_id(prefix: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(prefix).ok()?;
    let (mut i, mut depth) = (0usize, 0usize);
    while let Some(&b) = prefix.get(i) {
        match b {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'"' => {
                let start = i + 1;
                i += 1;
                while i < prefix.len() && prefix[i] != b'"' {
                    i += 1 + usize::from(prefix[i] == b'\\');
                }
                let key = s.get(start..i)?;
                i = (i + 1).min(prefix.len());
                while prefix.get(i).is_some_and(u8::is_ascii_whitespace) {
                    i += 1;
                }
                if depth == 1 && key == "id" && prefix.get(i) == Some(&b':') {
                    let rest = s[i + 1..].trim_start();
                    let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                    let delim = rest
                        .as_bytes()
                        .get(n)
                        .is_none_or(|c| matches!(c, b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n'));
                    return (n > 0 && delim).then(|| rest[..n].parse().ok()).flatten();
                }
            }
            _ => i += 1,
        }
    }
    None
}
