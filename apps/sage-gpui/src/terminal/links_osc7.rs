//! Host-aware OSC 7 `RemotePath` parsing and chunk-spanning scanner (`M2b`).

use sage_host_protocol::id::{RemoteOsKind, RemotePath};

const MAX_OSC7_TAIL_BYTES: usize = 4096;

/// Stateful chunk-spanning OSC 7 scanner returning `RemotePath` formatted per `RemoteOsKind`.
#[derive(Default)]
pub struct RemoteOsc7Scanner {
    tail: Vec<u8>,
}

impl RemoteOsc7Scanner {
    pub fn push(&mut self, chunk: &[u8], os: RemoteOsKind) -> Option<RemotePath> {
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(chunk);
        let (latest, keep_from) = scan_osc7_remote_buffer(&buf, os);
        if let Some(start) = keep_from {
            let rem = &buf[start..];
            if rem.len() <= MAX_OSC7_TAIL_BYTES {
                self.tail.extend_from_slice(rem);
            }
        }
        latest
    }
}

/// Parses an OSC 7 `file://...` URI into an opaque `RemotePath` using `RemoteOsKind` rules,
/// rejecting non-local hosts, UNC paths, NUL bytes, and non-`file` schemes.
pub fn parse_osc7_remote_path(raw_uri: &str, os: RemoteOsKind) -> Option<RemotePath> {
    let parsed = url::Url::parse(raw_uri.trim()).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    if let Some(host) = parsed.host_str()
        && !host.is_empty()
        && !host.eq_ignore_ascii_case("localhost")
    {
        return None;
    }
    let decoded = percent_decode_utf8(parsed.path())?;
    if decoded.is_empty()
        || decoded.contains('\0')
        || decoded.starts_with("//")
        || decoded.starts_with(r"\\")
    {
        return None;
    }
    let normalized = match os {
        RemoteOsKind::Windows => {
            let trimmed = decoded.strip_prefix('/').unwrap_or(&decoded);
            if trimmed.as_bytes().get(1) != Some(&b':') {
                return None;
            }
            trimmed.replace('/', "\\")
        }
        RemoteOsKind::Linux | RemoteOsKind::MacOs => decoded,
    };
    RemotePath::new(normalized).ok()
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn scan_osc7_remote_buffer(bytes: &[u8], os: RemoteOsKind) -> (Option<RemotePath>, Option<usize>) {
    const PREFIX: &[u8] = b"\x1b]7;";
    let mut latest: Option<RemotePath> = None;
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = bytes[i..].iter().position(|&b| b == 0x1b) else {
            return (latest, None);
        };
        let esc = i + rel;
        let rem = &bytes[esc..];
        if rem.len() < PREFIX.len() {
            if PREFIX.starts_with(rem) {
                return (latest, Some(esc));
            }
            i = esc + 1;
            continue;
        }
        if !rem.starts_with(PREFIX) {
            i = esc + 1;
            continue;
        }
        let start = esc + PREFIX.len();
        let mut end = start;
        let mut term_len = 0usize;
        while end < bytes.len() {
            if bytes[end] == 0x07 {
                term_len = 1;
                break;
            }
            if bytes[end] == 0x1b {
                if end + 1 == bytes.len() {
                    return (latest, Some(esc));
                }
                if bytes[end + 1] == b'\\' {
                    term_len = 2;
                    break;
                }
            }
            end += 1;
        }
        if term_len == 0 {
            return (latest, Some(esc));
        }
        if end > start
            && let Ok(raw_uri) = std::str::from_utf8(&bytes[start..end])
            && let Some(rp) = parse_osc7_remote_path(raw_uri, os)
        {
            latest = Some(rp);
        }
        i = end + term_len;
    }
    (latest, None)
}
