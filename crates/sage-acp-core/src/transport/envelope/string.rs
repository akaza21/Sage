use super::{
    EnvelopeId, EnvelopeScanner, Expect, METHOD_CAPTURE_MAX, ScanError, Token, TopField,
    types::ID_STR_MAX,
};

impl EnvelopeScanner {
    pub(super) fn feed_string(&mut self, byte: u8) -> Result<(), ScanError> {
        let Token::String {
            key,
            mut candidates,
            mut key_pos,
            escaped,
            unicode_digits,
            unicode_value,
            pending_high,
        } = self.token
        else {
            unreachable!("feed_string called for non-string token");
        };

        if !self.utf8.is_complete() {
            if pending_high.is_some() {
                return Err(ScanError::MalformedJson);
            }
            self.utf8.feed(byte)?;
            self.record_string_byte(key, &mut candidates, &mut key_pos, byte);
            self.token = Token::String {
                key,
                candidates,
                key_pos,
                escaped,
                unicode_digits,
                unicode_value,
                pending_high,
            };
            return Ok(());
        }

        if unicode_digits != 0 {
            let digit = (byte as char)
                .to_digit(16)
                .ok_or(ScanError::MalformedJson)? as u16;
            let value = (unicode_value << 4) | digit;
            if unicode_digits > 1 {
                self.token = Token::String {
                    key,
                    candidates,
                    key_pos,
                    escaped: false,
                    unicode_digits: unicode_digits - 1,
                    unicode_value: value,
                    pending_high,
                };
                return Ok(());
            }
            let next_pending = if let Some(high) = pending_high {
                if !(0xdc00..=0xdfff).contains(&value) {
                    return Err(ScanError::MalformedJson);
                }
                let code =
                    0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(value) - 0xdc00);
                let ch = char::from_u32(code).ok_or(ScanError::MalformedJson)?;
                self.record_char(key, &mut candidates, &mut key_pos, ch);
                None
            } else if (0xd800..=0xdbff).contains(&value) {
                Some(value)
            } else if (0xdc00..=0xdfff).contains(&value) {
                return Err(ScanError::MalformedJson);
            } else {
                let ch = char::from_u32(u32::from(value)).ok_or(ScanError::MalformedJson)?;
                self.record_char(key, &mut candidates, &mut key_pos, ch);
                None
            };
            self.token = Token::String {
                key,
                candidates,
                key_pos,
                escaped: false,
                unicode_digits: 0,
                unicode_value: 0,
                pending_high: next_pending,
            };
            return Ok(());
        }

        if escaped {
            if byte == b'u' {
                self.token = Token::String {
                    key,
                    candidates,
                    key_pos,
                    escaped: false,
                    unicode_digits: 4,
                    unicode_value: 0,
                    pending_high,
                };
                return Ok(());
            }
            if pending_high.is_some() {
                return Err(ScanError::MalformedJson);
            }
            let decoded = match byte {
                b'"' => b'"',
                b'\\' => b'\\',
                b'/' => b'/',
                b'b' => 0x08,
                b'f' => 0x0c,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                _ => return Err(ScanError::MalformedJson),
            };
            self.record_string_byte(key, &mut candidates, &mut key_pos, decoded);
            self.token = Token::String {
                key,
                candidates,
                key_pos,
                escaped: false,
                unicode_digits: 0,
                unicode_value: 0,
                pending_high: None,
            };
            return Ok(());
        }

        match byte {
            b'"' => {
                if pending_high.is_some() {
                    return Err(ScanError::MalformedJson);
                }
                self.token = Token::None;
                if self.opaque_depth > 0 {
                    return Ok(());
                }
                if key {
                    self.finish_key(candidates, key_pos)?;
                } else {
                    self.finish_string_value();
                }
                Ok(())
            }
            b'\\' => {
                self.token = Token::String {
                    key,
                    candidates,
                    key_pos,
                    escaped: true,
                    unicode_digits: 0,
                    unicode_value: 0,
                    pending_high,
                };
                Ok(())
            }
            0..=0x1f => Err(ScanError::MalformedJson),
            _ => {
                if pending_high.is_some() {
                    return Err(ScanError::MalformedJson);
                }
                self.utf8.feed(byte)?;
                self.record_string_byte(key, &mut candidates, &mut key_pos, byte);
                self.token = Token::String {
                    key,
                    candidates,
                    key_pos,
                    escaped: false,
                    unicode_digits: 0,
                    unicode_value: 0,
                    pending_high: None,
                };
                Ok(())
            }
        }
    }

    fn record_char(&mut self, key: bool, candidates: &mut u8, key_pos: &mut u8, ch: char) {
        let mut buf = [0_u8; 4];
        for &byte in ch.encode_utf8(&mut buf).as_bytes() {
            self.record_string_byte(key, candidates, key_pos, byte);
        }
    }

    fn record_string_byte(&mut self, key: bool, candidates: &mut u8, key_pos: &mut u8, byte: u8) {
        if self.opaque_depth > 0 || self.depth != 1 {
            return;
        }
        if key {
            let pos = usize::from(*key_pos);
            let mut mask = *candidates;
            for idx in 0..4_u8 {
                if (mask & (1 << idx)) == 0 {
                    continue;
                }
                let matches = self
                    .spec
                    .key_bytes(idx)
                    .and_then(|bytes| bytes.get(pos))
                    .is_some_and(|&expected| expected == byte);
                if !matches {
                    mask &= !(1 << idx);
                }
            }
            *candidates = mask;
            *key_pos = key_pos.saturating_add(1);
            return;
        }
        match self.active_field {
            TopField::Id => {
                let len = usize::from(self.id_str_len);
                if len < ID_STR_MAX {
                    self.id_str_buf[len] = byte;
                    self.id_str_len += 1;
                } else {
                    self.id_str_overflow = true;
                }
            }
            TopField::Method => {
                let len = usize::from(self.method_len);
                if len < METHOD_CAPTURE_MAX {
                    self.method_buf[len] = byte;
                    self.method_len += 1;
                } else {
                    self.method_overflow = true;
                }
            }
            TopField::None | TopField::Result | TopField::Error => {}
        }
    }

    fn finish_key(&mut self, candidates: u8, key_pos: u8) -> Result<(), ScanError> {
        self.active_field = TopField::None;
        if self.depth == 1 {
            let len = usize::from(key_pos);
            for idx in 0..4_u8 {
                if (candidates & (1 << idx)) != 0
                    && self
                        .spec
                        .key_bytes(idx)
                        .is_some_and(|bytes| bytes.len() == len)
                {
                    match idx {
                        0 => {
                            if self.id_seen {
                                return Err(ScanError::MalformedJson);
                            }
                            self.id_seen = true;
                            self.active_field = TopField::Id;
                        }
                        1 => {
                            if self.method_seen {
                                return Err(ScanError::MalformedJson);
                            }
                            self.method_seen = true;
                            self.active_field = TopField::Method;
                        }
                        2 => {
                            if self.has_result {
                                return Err(ScanError::MalformedJson);
                            }
                            self.has_result = true;
                            self.active_field = TopField::Result;
                        }
                        3 => {
                            if self.has_error {
                                return Err(ScanError::MalformedJson);
                            }
                            self.has_error = true;
                            self.active_field = TopField::Error;
                        }
                        _ => {}
                    }
                    break;
                }
            }
        }
        self.expect = Expect::Colon;
        Ok(())
    }

    fn finish_string_value(&mut self) {
        if self.depth == 1 {
            match self.active_field {
                TopField::Id => {
                    if self.id_str_overflow || self.id_str_len == 0 {
                        self.id = Some(EnvelopeId::Unaddressable);
                    } else {
                        self.id = Some(EnvelopeId::from_str_bytes(
                            &self.id_str_buf[..usize::from(self.id_str_len)],
                        ));
                    }
                }
                TopField::Method => {
                    self.method_valid = true;
                }
                TopField::None | TopField::Result | TopField::Error => {}
            }
        }
        self.finish_value();
    }
}
