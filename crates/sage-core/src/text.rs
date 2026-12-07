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
