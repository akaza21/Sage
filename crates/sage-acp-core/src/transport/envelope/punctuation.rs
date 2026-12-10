use super::{
    Container, EnvelopeScanner, Expect, MAX_EXACT_DEPTH, NumberState, ScanError, Token, TopField,
};

impl EnvelopeScanner {
    pub(super) fn feed_opaque(&mut self, byte: u8) -> Result<(), ScanError> {
        match byte {
            b'"' => {
                self.start_string(false);
                Ok(())
            }
            b'{' | b'[' => {
                self.opaque_depth = self
                    .opaque_depth
                    .checked_add(1)
                    .ok_or(ScanError::MalformedJson)?;
                Ok(())
            }
            b'}' | b']' => {
                self.opaque_depth -= 1;
                if self.opaque_depth == 0 {
                    self.depth = MAX_EXACT_DEPTH;
                    self.finish_value();
                }
                Ok(())
            }
            b' '
            | b'\t'
            | b':'
            | b','
            | b'-'
            | b'+'
            | b'.'
            | b'0'..=b'9'
            | b'e'
            | b'E'
            | b't'
            | b'r'
            | b'u'
            | b'f'
            | b'a'
            | b'l'
            | b's'
            | b'n' => Ok(()),
            _ => Err(ScanError::MalformedJson),
        }
    }

    pub(super) fn feed_punctuation(&mut self, byte: u8) -> Result<(), ScanError> {
        if self.opaque_depth > 0 {
            return self.feed_opaque(byte);
        }
        if matches!(byte, b' ' | b'\t') {
            return Ok(());
        }
        match self.expect {
            Expect::KeyOrEnd | Expect::Key => match byte {
                b'}' if matches!(self.expect, Expect::KeyOrEnd) => self.close(Container::Object)?,
                b'"' => self.start_string(true),
                _ => return Err(ScanError::MalformedJson),
            },
            Expect::Colon => {
                if byte != b':' {
                    return Err(ScanError::MalformedJson);
                }
                self.expect = Expect::Value;
            }
            Expect::ArrayValueOrEnd if byte == b']' => self.close(Container::Array)?,
            Expect::Value | Expect::ArrayValueOrEnd => {
                let top_id = self.depth == 1 && self.active_field == TopField::Id;
                let top_method = self.depth == 1 && self.active_field == TopField::Method;
                match byte {
                    b'{' if !top_id && !top_method => self.open(Container::Object)?,
                    b'[' if self.depth > 0 && !top_id && !top_method => {
                        self.open(Container::Array)?
                    }
                    b'"' => self.start_string(false),
                    b'-' | b'0'..=b'9' if !top_method => {
                        if top_id && (self.id.is_some() || byte == b'-') {
                            return Err(ScanError::MalformedJson);
                        }
                        let state = match byte {
                            b'-' => NumberState::Sign,
                            b'0' => NumberState::Zero,
                            _ => NumberState::Integer,
                        };
                        let value = if byte.is_ascii_digit() {
                            u64::from(byte - b'0')
                        } else {
                            0
                        };
                        self.token = Token::Number {
                            state,
                            id: top_id,
                            value,
                        };
                    }
                    b't' if !top_id && !top_method => {
                        self.token = Token::Literal {
                            bytes: b"true",
                            index: 1,
                        };
                    }
                    b'f' if !top_id && !top_method => {
                        self.token = Token::Literal {
                            bytes: b"false",
                            index: 1,
                        };
                    }
                    b'n' if !top_id && !top_method => {
                        self.token = Token::Literal {
                            bytes: b"null",
                            index: 1,
                        };
                    }
                    _ => return Err(ScanError::MalformedJson),
                }
            }
            Expect::CommaOrEnd => match (self.top_container(), byte) {
                (Some(Container::Object), b',') => self.expect = Expect::Key,
                (Some(Container::Array), b',') => self.expect = Expect::Value,
                (Some(Container::Object), b'}') => self.close(Container::Object)?,
                (Some(Container::Array), b']') => self.close(Container::Array)?,
                _ => return Err(ScanError::MalformedJson),
            },
            Expect::Done => return Err(ScanError::MalformedJson),
        }
        Ok(())
    }

    fn open(&mut self, kind: Container) -> Result<(), ScanError> {
        if self.depth >= MAX_EXACT_DEPTH {
            self.dense_depth_exceeded = true;
            self.opaque_depth = 1;
            return Ok(());
        }
        let bit = 1_u128 << self.depth;
        match kind {
            Container::Object => self.kinds &= !bit,
            Container::Array => self.kinds |= bit,
        }
        self.depth += 1;
        self.expect = match kind {
            Container::Object => Expect::KeyOrEnd,
            Container::Array => Expect::ArrayValueOrEnd,
        };
        Ok(())
    }

    fn close(&mut self, kind: Container) -> Result<(), ScanError> {
        if self.top_container() != Some(kind) {
            return Err(ScanError::MalformedJson);
        }
        self.depth -= 1;
        self.finish_value();
        Ok(())
    }

    pub(super) fn top_container(&self) -> Option<Container> {
        if self.depth == 0 {
            return None;
        }
        let bit = 1_u128 << (self.depth - 1);
        if (self.kinds & bit) == 0 {
            Some(Container::Object)
        } else {
            Some(Container::Array)
        }
    }

    pub(super) fn finish_value(&mut self) {
        if self.depth <= 1 {
            self.active_field = TopField::None;
        }
        self.expect = if self.depth == 0 {
            Expect::Done
        } else {
            Expect::CommaOrEnd
        };
    }

    pub(super) fn start_string(&mut self, key: bool) {
        let candidates = if key && self.opaque_depth == 0 && self.depth == 1 {
            self.spec.initial_mask()
        } else {
            0
        };
        self.token = Token::String {
            key,
            candidates,
            key_pos: 0,
            escaped: false,
            unicode_digits: 0,
            unicode_value: 0,
            pending_high: None,
        };
    }
}
