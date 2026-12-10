use thiserror::Error;

use super::BoundedMethodTag;

mod punctuation;
mod string;
mod types;
mod utf8;

pub(super) use types::ID_STR_MAX;
pub use types::{EnvelopeId, EnvelopeKind, EnvelopeReason, EnvelopeSpec, ScannedEnvelope};
use utf8::{Utf8Error, Utf8Validator};

pub(super) const MAX_EXACT_DEPTH: u16 = 128;
pub(super) const METHOD_CAPTURE_MAX: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(super) enum ScanError {
    #[error("invalid utf-8 byte")]
    InvalidUtf8,
    #[error("malformed json frame")]
    MalformedJson,
}

impl From<Utf8Error> for ScanError {
    fn from(_: Utf8Error) -> Self {
        Self::InvalidUtf8
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Container {
    Object,
    Array,
}

#[derive(Clone, Copy)]
pub(super) enum Expect {
    Value,
    ArrayValueOrEnd,
    KeyOrEnd,
    Key,
    Colon,
    CommaOrEnd,
    Done,
}

#[derive(Clone, Copy)]
pub(super) enum NumberState {
    Sign,
    Zero,
    Integer,
    Dot,
    Fraction,
    Exponent,
    ExponentSign,
    ExponentDigits,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TopField {
    None,
    Id,
    Method,
    Result,
    Error,
}

#[derive(Clone, Copy)]
pub(super) enum Token {
    None,
    String {
        key: bool,
        candidates: u8,
        key_pos: u8,
        escaped: bool,
        unicode_digits: u8,
        unicode_value: u16,
        pending_high: Option<u16>,
    },
    Number {
        state: NumberState,
        id: bool,
        value: u64,
    },
    Literal {
        bytes: &'static [u8],
        index: usize,
    },
}

/// Fixed-size, heap-free streaming JSON envelope scanner.
pub struct EnvelopeScanner {
    pub(super) spec: EnvelopeSpec,
    pub(super) depth: u16,
    pub(super) kinds: u128,
    pub(super) opaque_depth: u16,
    pub(super) dense_depth_exceeded: bool,
    pub(super) expect: Expect,
    pub(super) token: Token,
    pub(super) active_field: TopField,
    pub(super) id: Option<EnvelopeId>,
    pub(super) id_seen: bool,
    pub(super) id_str_buf: [u8; ID_STR_MAX],
    pub(super) id_str_len: u16,
    pub(super) id_str_overflow: bool,
    pub(super) method_buf: [u8; METHOD_CAPTURE_MAX],
    pub(super) method_len: u8,
    pub(super) method_overflow: bool,
    pub(super) method_seen: bool,
    pub(super) method_valid: bool,
    pub(super) has_result: bool,
    pub(super) has_error: bool,
    bytes_seen: u64,
    pub(super) utf8: Utf8Validator,
}

impl EnvelopeScanner {
    pub fn new(spec: EnvelopeSpec) -> Self {
        Self {
            spec,
            depth: 0,
            kinds: 0,
            opaque_depth: 0,
            dense_depth_exceeded: false,
            expect: Expect::Value,
            token: Token::None,
            active_field: TopField::None,
            id: None,
            id_seen: false,
            id_str_buf: [0; ID_STR_MAX],
            id_str_len: 0,
            id_str_overflow: false,
            method_buf: [0; METHOD_CAPTURE_MAX],
            method_len: 0,
            method_overflow: false,
            method_seen: false,
            method_valid: false,
            has_result: false,
            has_error: false,
            bytes_seen: 0,
            utf8: Utf8Validator::new(),
        }
    }

    pub(super) fn bytes_seen(&self) -> u64 {
        self.bytes_seen
    }

    pub(super) fn method_tag(&self) -> Option<BoundedMethodTag> {
        if !self.method_valid || self.method_len == 0 {
            return None;
        }
        let raw = std::str::from_utf8(&self.method_buf[..usize::from(self.method_len)]).ok()?;
        BoundedMethodTag::from_str_sanitized(raw)
    }

    pub(super) fn feed(&mut self, byte: u8) -> Result<(), ScanError> {
        self.bytes_seen = self.bytes_seen.saturating_add(1);
        let mut retry = true;
        while retry {
            retry = false;
            match self.token {
                Token::String { .. } => self.feed_string(byte)?,
                Token::Number { state, id, value } => {
                    retry = self.feed_number(byte, state, id, value)?;
                }
                Token::Literal { bytes, index } => {
                    if bytes.get(index) != Some(&byte) {
                        return Err(ScanError::MalformedJson);
                    }
                    if index + 1 == bytes.len() {
                        self.token = Token::None;
                        self.finish_value();
                    } else {
                        self.token = Token::Literal {
                            bytes,
                            index: index + 1,
                        };
                    }
                }
                Token::None => self.feed_punctuation(byte)?,
            }
        }
        Ok(())
    }

    fn feed_number(
        &mut self,
        byte: u8,
        state: NumberState,
        id: bool,
        value: u64,
    ) -> Result<bool, ScanError> {
        let next = match (state, byte) {
            (NumberState::Sign, b'0') => Some(NumberState::Zero),
            (NumberState::Sign, b'1'..=b'9') => Some(NumberState::Integer),
            (NumberState::Zero | NumberState::Integer, b'.') => Some(NumberState::Dot),
            (NumberState::Integer, b'0'..=b'9') => Some(NumberState::Integer),
            (NumberState::Dot | NumberState::Fraction, b'0'..=b'9') => Some(NumberState::Fraction),
            (NumberState::Zero | NumberState::Integer | NumberState::Fraction, b'e' | b'E') => {
                Some(NumberState::Exponent)
            }
            (NumberState::Exponent, b'+' | b'-') => Some(NumberState::ExponentSign),
            (
                NumberState::Exponent | NumberState::ExponentSign | NumberState::ExponentDigits,
                b'0'..=b'9',
            ) => Some(NumberState::ExponentDigits),
            _ => None,
        };
        if let Some(next) = next {
            let value = if id {
                if !matches!(next, NumberState::Zero | NumberState::Integer) {
                    return Err(ScanError::MalformedJson);
                }
                value
                    .checked_mul(10)
                    .and_then(|n| n.checked_add(u64::from(byte - b'0')))
                    .ok_or(ScanError::MalformedJson)?
            } else {
                value
            };
            self.token = Token::Number {
                state: next,
                id,
                value,
            };
            return Ok(false);
        }
        if !matches!(
            state,
            NumberState::Zero
                | NumberState::Integer
                | NumberState::Fraction
                | NumberState::ExponentDigits
        ) {
            return Err(ScanError::MalformedJson);
        }
        if id && (value > i64::MAX as u64 || self.id.replace(EnvelopeId::Num(value)).is_some()) {
            return Err(ScanError::MalformedJson);
        }
        self.token = Token::None;
        self.finish_value();
        Ok(true)
    }

    pub fn finish(&self, reason: EnvelopeReason) -> ScannedEnvelope {
        let method = self.method_tag();
        let kind = if !self.is_complete() {
            EnvelopeKind::Malformed
        } else {
            self.classify()
        };
        ScannedEnvelope {
            kind,
            id: self.id.clone(),
            method,
            bytes: self.bytes_seen,
            dense_depth_exceeded: self.dense_depth_exceeded,
            reason,
        }
    }

    fn classify(&self) -> EnvelopeKind {
        let has_id = self.id.is_some();
        let has_method = self.method_valid;
        let is_response_type = has_method
            && !self.method_overflow
            && self.spec.response_type.is_some_and(|expected| {
                &self.method_buf[..usize::from(self.method_len)] == expected
            });
        if has_id {
            if is_response_type {
                return EnvelopeKind::Response;
            }
            if has_method {
                return EnvelopeKind::Request;
            }
            if self.spec.result_key.is_some() || self.spec.error_key.is_some() {
                if self.has_result ^ self.has_error {
                    return EnvelopeKind::Response;
                }
                return EnvelopeKind::Malformed;
            }
            return EnvelopeKind::Response;
        }
        if has_method {
            EnvelopeKind::Notification
        } else {
            EnvelopeKind::Malformed
        }
    }

    fn is_complete(&self) -> bool {
        matches!(self.token, Token::None)
            && matches!(self.expect, Expect::Done)
            && self.depth == 0
            && self.opaque_depth == 0
            && self.utf8.is_complete()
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
                id: scanner.id.clone(),
                method: scanner.method_tag(),
                bytes: bytes.len() as u64,
                dense_depth_exceeded: scanner.dense_depth_exceeded,
                reason,
            };
        }
    }
    scanner.finish(reason)
}
