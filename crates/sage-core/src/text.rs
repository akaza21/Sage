pub fn clip_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub fn truncate_utf8(text: &mut String, max_bytes: usize) {
    text.truncate(clip_utf8(text, max_bytes).len());
}

/// The text after `prefix`, whose ASCII letters may be upper or lower case.
pub fn after_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let (start, rest) = text.split_at_checked(prefix.len())?;
    start.eq_ignore_ascii_case(prefix).then_some(rest)
}

/// The first `max_chars` letters of `text`, followed by `ending` if some are left out.
pub fn clip_chars(text: &str, max_chars: usize, ending: &str) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}{ending}", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// `1 file`, `2 files`: a number with the word it counts.
pub fn counted(count: usize, noun: &str) -> String {
    let ending = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{ending}")
}

/// Overwrites every byte in `bytes` with zero using volatile writes and a
/// compiler fence so secret buffers are not optimized away before release.
pub fn wipe_bytes(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: Each reference points to valid initialized memory inside `bytes`.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Overwrites the UTF-8 buffer of `s` with zero bytes before clearing it.
pub fn wipe_string(s: &mut String) {
    // SAFETY: Writing zero bytes preserves UTF-8 validity (ASCII NUL) before clearing.
    unsafe { wipe_bytes(s.as_bytes_mut()) };
    s.clear();
}

#[cfg(test)]
mod tests {
    use super::clip_utf8;

    #[test]
    fn clips_to_the_last_whole_character_within_the_byte_cap() {
        assert_eq!(clip_utf8("abc", 3), "abc");
        assert_eq!(clip_utf8("abcd", 3), "abc");
        assert_eq!(clip_utf8("aé", 2), "a");
        assert_eq!(clip_utf8("aé", 3), "aé");
        assert_eq!(clip_utf8("€", 2), "");
        assert_eq!(clip_utf8("", 0), "");
    }
}
