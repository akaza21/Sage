//! One bounded read shared by bindings that load a whole local file.
use std::io::Read;

/// Reads at most `limit` bytes; `Ok(None)` when the source holds more.
pub fn read_capped(source: impl Read, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    source
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Ok(None);
    }
    bytes.shrink_to_fit();
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::read_capped;

    #[test]
    fn admits_exactly_the_limit_and_refuses_one_byte_more() {
        assert_eq!(read_capped(&b"abc"[..], 3).unwrap(), Some(b"abc".to_vec()));
        assert_eq!(read_capped(&b"abcd"[..], 3).unwrap(), None);
        assert_eq!(read_capped(&b""[..], 0).unwrap(), Some(Vec::new()));
        assert_eq!(read_capped(&b"a"[..], 0).unwrap(), None);
    }
}
