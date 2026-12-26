use super::{EnvelopeId, EnvelopeScanner, Expect, Malformed, StringToken, Token, TopField};

impl EnvelopeScanner {
    pub(super) fn feed_string(
        &mut self,
        byte: u8,
        mut string: StringToken,
    ) -> Result<(), Malformed> {
        if !self.utf8.is_complete() {
            self.utf8.feed(byte)?;
            self.capture(&mut string, byte);
        } else if string.unicode_digits > 0 {
            let digit = char::from(byte).to_digit(16).ok_or(Malformed)?;
            string.unicode_value = (string.unicode_value << 4) | digit as u16;
            string.unicode_digits -= 1;
            if string.unicode_digits == 0 {
                self.capture_utf16(&mut string)?;
            }
        } else if string.escaped && byte == b'u' {
            string.escaped = false;
            string.unicode_digits = 4;
        } else if byte == b'\\' && !string.escaped {
            string.escaped = true;
        } else if string.pending_high.is_some() {
            return Err(Malformed);
        } else if string.escaped {
            string.escaped = false;
            let decoded = match byte {
                b'"' | b'\\' | b'/' => byte,
                b'b' => 0x08,
                b'f' => 0x0c,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                _ => return Err(Malformed),
            };
            self.capture(&mut string, decoded);
        } else if byte == b'"' {
            self.token = Token::None;
            return if self.opaque_depth > 0 {
                Ok(())
            } else if string.key {
                self.finish_key(string)
            } else {
                self.finish_string_value();
                Ok(())
            };
        } else if byte < 0x20 {
            return Err(Malformed);
        } else {
            self.utf8.feed(byte)?;
            self.capture(&mut string, byte);
        }
        self.token = Token::String(string);
        Ok(())
    }

    fn capture_utf16(&mut self, string: &mut StringToken) -> Result<(), Malformed> {
        let unit = std::mem::take(&mut string.unicode_value);
        let high = string.pending_high.take();
        if high.is_none() && (0xd800..=0xdbff).contains(&unit) {
            string.pending_high = Some(unit);
            return Ok(());
        }
        for decoded in char::decode_utf16(high.into_iter().chain([unit])) {
            let decoded = decoded.map_err(|_| Malformed)?;
            for &byte in decoded.encode_utf8(&mut [0; 4]).as_bytes() {
                self.capture(string, byte);
            }
        }
        Ok(())
    }

    fn capture(&mut self, string: &mut StringToken, byte: u8) {
        if string.key {
            if self.depth == 1 {
                for (index, key) in self.spec.keys.iter().enumerate() {
                    if key.get(usize::from(string.key_len)) != Some(&byte) {
                        string.candidates &= !(1 << index);
                    }
                }
                string.key_len = string.key_len.saturating_add(1);
            }
            return;
        }
        match self.active_field {
            Some(TopField::Id) => self.id_text.push(byte),
            Some(TopField::Method) => self.method.push(byte),
            _ => {}
        }
    }

    fn finish_key(&mut self, string: StringToken) -> Result<(), Malformed> {
        self.active_field = TopField::ALL.into_iter().find(|&field| {
            string.key_len > 0
                && string.candidates & field.bit() != 0
                && self.spec.key(field).len() == usize::from(string.key_len)
        });
        if let Some(field) = self.active_field {
            if self.has(field) {
                return Err(Malformed);
            }
            self.seen |= field.bit();
        }
        self.expect = Expect::Colon;
        Ok(())
    }

    fn finish_string_value(&mut self) {
        match self.active_field {
            Some(TopField::Id) if self.id_text.overflow || self.id_text.len == 0 => {
                self.id = Some(EnvelopeId::Unaddressable);
            }
            Some(TopField::Id) => {
                self.id = Some(EnvelopeId::Str {
                    bytes: self.id_text.bytes,
                    len: self.id_text.len,
                });
            }
            Some(TopField::Method) => self.method_valid = true,
            _ => {}
        }
        self.finish_value();
    }
}
