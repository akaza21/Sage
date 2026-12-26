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
