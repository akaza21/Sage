use super::{
    EnvelopeScanner, Expect, MAX_EXACT_DEPTH, Malformed, NumberState, NumberToken, StringToken,
    Token, TopField,
};

impl EnvelopeScanner {
    fn feed_opaque(&mut self, byte: u8) -> Result<(), Malformed> {
        match byte {
            b'"' => self.start_string(false),
            b'{' | b'[' => {
                self.opaque_depth = self.opaque_depth.checked_add(1).ok_or(Malformed)?;
            }
            b'}' | b']' => {
                self.opaque_depth -= 1;
                if self.opaque_depth == 0 {
                    self.finish_value();
                }
            }
            _ if b" \t:,-+.0123456789eEtrufalsn".contains(&byte) => {}
            _ => return Err(Malformed),
        }
        Ok(())
    }

    pub(super) fn feed_punctuation(&mut self, byte: u8) -> Result<(), Malformed> {
        if self.opaque_depth > 0 {
            return self.feed_opaque(byte);
        }
        if matches!(byte, b' ' | b'\t') {
            return Ok(());
        }
        let id = self.active_field == Some(TopField::Id);
        let method = self.active_field == Some(TopField::Method);
        let any_value = !id && !method;
        match (self.expect, byte) {
            (Expect::KeyOrEnd, b'}') | (Expect::ArrayValueOrEnd, b']') => self.close(),
            (Expect::KeyOrEnd | Expect::Key, b'"') => self.start_string(true),
            (Expect::Colon, b':') => self.expect = Expect::Value,
            (Expect::CommaOrEnd, b',') => {
                self.expect = if self.in_array() {
                    Expect::Value
                } else {
                    Expect::Key
                };
            }
            (Expect::CommaOrEnd, b'}') if !self.in_array() => self.close(),
            (Expect::CommaOrEnd, b']') if self.in_array() => self.close(),
            (Expect::Value | Expect::ArrayValueOrEnd, _) => match byte {
                b'"' => self.start_string(false),
                b'{' if any_value => self.open(false),
                b'[' if any_value && self.depth > 0 => self.open(true),
                b't' if any_value => self.token = Token::Literal(b"rue"),
                b'f' if any_value => self.token = Token::Literal(b"alse"),
                b'n' if any_value => self.token = Token::Literal(b"ull"),
                b'-' if any_value => self.start_number(NumberState::Sign, false, 0),
                b'0' if !method => self.start_number(NumberState::Zero, id, 0),
                b'1'..=b'9' if !method => {
                    self.start_number(NumberState::Integer, id, u64::from(byte - b'0'));
                }
                _ => return Err(Malformed),
            },
            _ => return Err(Malformed),
        }
        Ok(())
    }

    fn open(&mut self, array: bool) {
        if self.depth >= MAX_EXACT_DEPTH {
            self.dense_depth_exceeded = true;
            self.opaque_depth = 1;
            return;
        }
        let bit = 1_u128 << self.depth;
        self.arrays = if array {
            self.arrays | bit
        } else {
            self.arrays & !bit
        };
        self.depth += 1;
        self.expect = if array {
            Expect::ArrayValueOrEnd
        } else {
            Expect::KeyOrEnd
        };
    }

    fn close(&mut self) {
        self.depth -= 1;
        self.finish_value();
    }

    fn in_array(&self) -> bool {
        self.arrays & (1 << (self.depth - 1)) != 0
    }

    pub(super) fn finish_value(&mut self) {
        self.active_field = None;
        self.expect = if self.depth == 0 {
            Expect::Done
        } else {
            Expect::CommaOrEnd
        };
    }

    fn start_number(&mut self, state: NumberState, id: bool, value: u64) {
        self.token = Token::Number(NumberToken { state, id, value });
    }

    fn start_string(&mut self, key: bool) {
        self.token = Token::String(StringToken {
            key,
            candidates: 0b1111,
            ..StringToken::default()
        });
    }
}
