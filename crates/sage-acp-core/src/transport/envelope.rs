use super::BoundedMethodTag;

mod punctuation;
mod string;
mod types;
mod utf8;

pub use types::{EnvelopeId, EnvelopeKind, EnvelopeReason, EnvelopeSpec, ScannedEnvelope};
use types::{ID_STR_MAX, TopField};
use utf8::Utf8Validator;

const MAX_EXACT_DEPTH: u16 = 128;
const METHOD_CAPTURE_MAX: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Malformed;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    Value,
    ArrayValueOrEnd,
    KeyOrEnd,
    Key,
    Colon,
    CommaOrEnd,
    Done,
}

#[derive(Clone, Copy)]
enum NumberState {
    Sign,
    Zero,
    Integer,
    Dot,
    Fraction,
    Exponent,
    ExponentSign,
    ExponentDigits,
}

#[derive(Clone, Copy)]
struct NumberToken {
    state: NumberState,
    id: bool,
    value: u64,
}

#[derive(Clone, Copy, Default)]
struct StringToken {
    key: bool,
    candidates: u8,
    key_len: u8,
    escaped: bool,
    unicode_digits: u8,
    unicode_value: u16,
    pending_high: Option<u16>,
}

#[derive(Clone, Copy)]
enum Token {
    None,
    String(StringToken),
    Number(NumberToken),
    Literal(&'static [u8]),
}

struct Captured<const MAX: usize> {
    bytes: [u8; MAX],
    len: u16,
    overflow: bool,
}

impl<const MAX: usize> Captured<MAX> {
    const EMPTY: Self = Self {
        bytes: [0; MAX],
        len: 0,
        overflow: false,
    };

    fn push(&mut self, byte: u8) {
        if let Some(slot) = self.bytes.get_mut(usize::from(self.len)) {
            *slot = byte;
            self.len += 1;
        } else {
            self.overflow = true;
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// Fixed-size, heap-free streaming JSON envelope scanner.
pub struct EnvelopeScanner {
    spec: EnvelopeSpec,
    depth: u16,
    arrays: u128,
    opaque_depth: u16,
    dense_depth_exceeded: bool,
    expect: Expect,
    token: Token,
    active_field: Option<TopField>,
    seen: u8,
    id: Option<EnvelopeId>,
    id_text: Captured<ID_STR_MAX>,
    method: Captured<METHOD_CAPTURE_MAX>,
    method_valid: bool,
    bytes_seen: u64,
    utf8: Utf8Validator,
}

impl EnvelopeScanner {
    pub fn new(spec: EnvelopeSpec) -> Self {
        Self {
            spec,
            depth: 0,
            arrays: 0,
            opaque_depth: 0,
            dense_depth_exceeded: false,
            expect: Expect::Value,
            token: Token::None,
            active_field: None,
            seen: 0,
            id: None,
            id_text: Captured::EMPTY,
            method: Captured::EMPTY,
            method_valid: false,
            bytes_seen: 0,
            utf8: Utf8Validator::new(),
        }
    }

    pub(super) fn bytes_seen(&self) -> u64 {
        self.bytes_seen
    }

    pub(super) fn method_tag(&self) -> Option<BoundedMethodTag> {
        if !self.method_valid {
            return None;
        }
        BoundedMethodTag::from_str_sanitized(std::str::from_utf8(self.method.as_bytes()).ok()?)
    }

    fn has(&self, field: TopField) -> bool {
        self.seen & field.bit() != 0
    }

    pub(super) fn feed(&mut self, byte: u8) -> Result<(), Malformed> {
        self.bytes_seen = self.bytes_seen.saturating_add(1);
        match self.token {
            Token::String(string) => return self.feed_string(byte, string),
            Token::Number(number) => {
                if self.feed_number(byte, number)? {
                    return Ok(());
                }
            }
            Token::Literal(rest) => {
                let rest = rest.strip_prefix(&[byte]).ok_or(Malformed)?;
                self.token = Token::Literal(rest);
                if rest.is_empty() {
                    self.token = Token::None;
                    self.finish_value();
                }
                return Ok(());
            }
            Token::None => {}
        }
        self.feed_punctuation(byte)
    }

    fn feed_number(&mut self, byte: u8, number: NumberToken) -> Result<bool, Malformed> {
        use NumberState::*;
        let NumberToken { state, id, value } = number;
        let next = match (state, byte) {
            (Sign, b'0') => Zero,
            (Sign | Integer, b'0'..=b'9') => Integer,
            (Zero | Integer, b'.') => Dot,
            (Dot | Fraction, b'0'..=b'9') => Fraction,
            (Zero | Integer | Fraction, b'e' | b'E') => Exponent,
            (Exponent, b'+' | b'-') => ExponentSign,
            (Exponent | ExponentSign | ExponentDigits, b'0'..=b'9') => ExponentDigits,
            (Zero | Integer | Fraction | ExponentDigits, _) => {
                if id {
                    if value > i64::MAX as u64 {
                        return Err(Malformed);
                    }
                    self.id = Some(EnvelopeId::Num(value));
                }
                self.token = Token::None;
                self.finish_value();
                return Ok(false);
            }
            _ => return Err(Malformed),
        };
        let value = match (id, next) {
            (false, _) => value,
            (true, Integer) => value
                .checked_mul(10)
                .and_then(|value| value.checked_add(u64::from(byte - b'0')))
                .ok_or(Malformed)?,
            _ => return Err(Malformed),
        };
        self.token = Token::Number(NumberToken {
            state: next,
            id,
            value,
        });
        Ok(true)
    }

    pub fn finish(&self, reason: EnvelopeReason) -> ScannedEnvelope {
        ScannedEnvelope {
            kind: self.classify(),
            id: self.id.clone(),
            method: self.method_tag(),
            bytes: self.bytes_seen,
            dense_depth_exceeded: self.dense_depth_exceeded,
            reason,
        }
    }

    fn classify(&self) -> EnvelopeKind {
        if !matches!((self.token, self.expect), (Token::None, Expect::Done)) {
            return EnvelopeKind::Malformed;
        }
        let is_response = self.method_valid
            && !self.method.overflow
            && self.spec.response_type == Some(self.method.as_bytes());
        let answers = !self.spec.key(TopField::Result).is_empty();
        match (self.id.is_some(), self.method_valid) {
            (true, _) if is_response => EnvelopeKind::Response,
            (true, true) => EnvelopeKind::Request,
            (true, false) if answers && self.has(TopField::Result) == self.has(TopField::Error) => {
                EnvelopeKind::Malformed
            }
            (true, false) => EnvelopeKind::Response,
            (false, true) => EnvelopeKind::Notification,
            (false, false) => EnvelopeKind::Malformed,
        }
    }
}

/// Scans an already-assembled `<= 1 MiB` frame whose structural validation
/// failed with a density overflow, producing the same `ScannedEnvelope` used
/// for oversized lines.
pub fn scan_envelope(bytes: &[u8], spec: EnvelopeSpec, reason: EnvelopeReason) -> ScannedEnvelope {
    let mut scanner = EnvelopeScanner::new(spec);
    for &byte in bytes {
        if scanner.feed(byte).is_err() {
            return ScannedEnvelope {
                kind: EnvelopeKind::Malformed,
                bytes: bytes.len() as u64,
                ..scanner.finish(reason)
            };
        }
    }
    scanner.finish(reason)
}
