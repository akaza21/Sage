use std::collections::HashSet;

use sage_core::limits::LIMITS;

pub const MAX_JSON_DEPTH: usize = LIMITS.wire.json_depth as usize;
pub const MAX_JSON_NODES: usize = LIMITS.wire.json_nodes as usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JsonValidationError {
    EmptyFrame,
    FrameTooLarge { len: usize, max_bytes: usize },
    NulByte,
    InvalidUtf8,
    DepthExceeded { max_depth: usize },
    NodeLimitExceeded { max_nodes: usize },
    DuplicateKey,
    RootNotObject,
    Truncated,
    InvalidJson,
}

pub(crate) fn validate_json_structure_raw(
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(), JsonValidationError> {
    if bytes.is_empty() {
        return Err(JsonValidationError::EmptyFrame);
    }
    if bytes.len() > max_bytes {
        return Err(JsonValidationError::FrameTooLarge {
            len: bytes.len(),
            max_bytes,
        });
    }
    if bytes.contains(&0) {
        return Err(JsonValidationError::NulByte);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| JsonValidationError::InvalidUtf8)?;
    JsonValidator::new(text.as_bytes()).validate()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ObjExpect {
    KeyOrEnd,
    Key,
    Colon,
    Value,
    CommaOrEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrExpect {
    ValueOrEnd,
    Value,
    CommaOrEnd,
}

enum Container {
    Object {
        keys: HashSet<String>,
        expect: ObjExpect,
    },
    Array {
        expect: ArrExpect,
    },
}

struct JsonValidator<'a> {
    bytes: &'a [u8],
    pos: usize,
    nodes: usize,
    stack: Vec<Container>,
}

impl<'a> JsonValidator<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            nodes: 0,
            stack: Vec::with_capacity(8),
        }
    }

    fn validate(mut self) -> Result<(), JsonValidationError> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return Err(JsonValidationError::Truncated);
        }
        if self.bytes[self.pos] != b'{' {
            return Err(JsonValidationError::RootNotObject);
        }
        self.push_object()?;
        self.pos += 1;

        while !self.stack.is_empty() {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                return Err(JsonValidationError::Truncated);
            }
            let b = self.bytes[self.pos];
            let top_kind = match self.stack.last().expect("non-empty stack") {
                Container::Object { expect, .. } => Ok(*expect),
                Container::Array { expect } => Err(*expect),
            };
            match top_kind {
                Ok(ObjExpect::KeyOrEnd) => {
                    if b == b'}' {
                        self.stack.pop();
                        self.pos += 1;
                        self.after_value();
                    } else if b == b'"' {
                        let key = self.parse_string()?;
                        self.insert_key(key)?;
                        self.set_obj_expect(ObjExpect::Colon);
                    } else {
                        return Err(JsonValidationError::InvalidJson);
                    }
                }
                Ok(ObjExpect::Key) => {
                    if b != b'"' {
                        return Err(JsonValidationError::InvalidJson);
                    }
                    let key = self.parse_string()?;
                    self.insert_key(key)?;
                    self.set_obj_expect(ObjExpect::Colon);
                }
                Ok(ObjExpect::Colon) => {
                    if b != b':' {
                        return Err(JsonValidationError::InvalidJson);
                    }
                    self.pos += 1;
                    self.set_obj_expect(ObjExpect::Value);
                }
                Ok(ObjExpect::Value) => {
                    self.set_obj_expect(ObjExpect::CommaOrEnd);
                    self.parse_value_start(b)?;
                }
                Ok(ObjExpect::CommaOrEnd) => {
                    if b == b',' {
                        self.pos += 1;
                        self.set_obj_expect(ObjExpect::Key);
                    } else if b == b'}' {
                        self.stack.pop();
                        self.pos += 1;
                        self.after_value();
                    } else {
                        return Err(JsonValidationError::InvalidJson);
                    }
                }
                Err(ArrExpect::ValueOrEnd) => {
                    if b == b']' {
                        self.stack.pop();
                        self.pos += 1;
                        self.after_value();
                    } else {
                        self.set_arr_expect(ArrExpect::CommaOrEnd);
                        self.parse_value_start(b)?;
                    }
                }
                Err(ArrExpect::Value) => {
                    self.set_arr_expect(ArrExpect::CommaOrEnd);
                    self.parse_value_start(b)?;
                }
                Err(ArrExpect::CommaOrEnd) => {
                    if b == b',' {
                        self.pos += 1;
                        self.set_arr_expect(ArrExpect::Value);
                    } else if b == b']' {
                        self.stack.pop();
                        self.pos += 1;
                        self.after_value();
                    } else {
                        return Err(JsonValidationError::InvalidJson);
                    }
                }
            }
        }

        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(JsonValidationError::InvalidJson);
        }
        Ok(())
    }

    fn count_node(&mut self) -> Result<(), JsonValidationError> {
        self.nodes += 1;
        if self.nodes > MAX_JSON_NODES {
            return Err(JsonValidationError::NodeLimitExceeded {
                max_nodes: MAX_JSON_NODES,
            });
        }
        Ok(())
    }

    fn push_object(&mut self) -> Result<(), JsonValidationError> {
        self.count_node()?;
        if self.stack.len() >= MAX_JSON_DEPTH {
            return Err(JsonValidationError::DepthExceeded {
                max_depth: MAX_JSON_DEPTH,
            });
        }
        self.stack.push(Container::Object {
            keys: HashSet::new(),
            expect: ObjExpect::KeyOrEnd,
        });
        Ok(())
    }

    fn push_array(&mut self) -> Result<(), JsonValidationError> {
        self.count_node()?;
        if self.stack.len() >= MAX_JSON_DEPTH {
            return Err(JsonValidationError::DepthExceeded {
                max_depth: MAX_JSON_DEPTH,
            });
        }
        self.stack.push(Container::Array {
            expect: ArrExpect::ValueOrEnd,
        });
        Ok(())
    }

    fn insert_key(&mut self, key: String) -> Result<(), JsonValidationError> {
        if let Some(Container::Object { keys, .. }) = self.stack.last_mut()
            && !keys.insert(key)
        {
            return Err(JsonValidationError::DuplicateKey);
        }
        Ok(())
    }

    fn set_obj_expect(&mut self, next: ObjExpect) {
        if let Some(Container::Object { expect, .. }) = self.stack.last_mut() {
            *expect = next;
        }
    }

    fn set_arr_expect(&mut self, next: ArrExpect) {
        if let Some(Container::Array { expect }) = self.stack.last_mut() {
            *expect = next;
        }
    }

    fn after_value(&mut self) {
        match self.stack.last_mut() {
            Some(Container::Object { expect, .. }) => *expect = ObjExpect::CommaOrEnd,
            Some(Container::Array { expect }) => *expect = ArrExpect::CommaOrEnd,
            None => {}
        }
    }

    fn parse_value_start(&mut self, b: u8) -> Result<(), JsonValidationError> {
        match b {
            b'{' => {
                self.push_object()?;
                self.pos += 1;
            }
            b'[' => {
                self.push_array()?;
                self.pos += 1;
            }
            b'"' => {
                self.count_node()?;
                let _ = self.parse_string()?;
                self.after_value();
            }
            b't' => {
                self.count_node()?;
                self.expect_literal(b"true")?;
                self.after_value();
            }
            b'f' => {
                self.count_node()?;
                self.expect_literal(b"false")?;
                self.after_value();
            }
            b'n' => {
                self.count_node()?;
                self.expect_literal(b"null")?;
                self.after_value();
            }
            b'-' | b'0'..=b'9' => {
                self.count_node()?;
                self.parse_number()?;
                self.after_value();
            }
            _ => return Err(JsonValidationError::InvalidJson),
        }
        Ok(())
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), JsonValidationError> {
        let end = self.pos + lit.len();
        if end > self.bytes.len() {
            return Err(JsonValidationError::Truncated);
        }
        if &self.bytes[self.pos..end] != lit {
            return Err(JsonValidationError::InvalidJson);
        }
        self.pos = end;
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, JsonValidationError> {
        self.pos += 1;
        let start = self.pos;
        let mut has_escape = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                let raw = &self.bytes[start..self.pos];
                self.pos += 1;
                if !has_escape {
                    let s =
                        std::str::from_utf8(raw).map_err(|_| JsonValidationError::InvalidUtf8)?;
                    return Ok(s.to_owned());
                }
                let full = &self.bytes[start - 1..self.pos];
                return serde_json::from_slice::<String>(full)
                    .map_err(|_| JsonValidationError::InvalidJson);
            }
            if b < 0x20 {
                return Err(JsonValidationError::InvalidJson);
            }
            if b == b'\\' {
                has_escape = true;
                self.pos += 1;
                if self.pos >= self.bytes.len() {
                    return Err(JsonValidationError::Truncated);
                }
                match self.bytes[self.pos] {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.pos += 1,
                    b'u' => {
                        self.pos += 1;
                        if self.pos + 4 > self.bytes.len() {
                            return Err(JsonValidationError::Truncated);
                        }
                        if !self.bytes[self.pos..self.pos + 4]
                            .iter()
                            .all(u8::is_ascii_hexdigit)
                        {
                            return Err(JsonValidationError::InvalidJson);
                        }
                        self.pos += 4;
                    }
                    _ => return Err(JsonValidationError::InvalidJson),
                }
            } else {
                self.pos += 1;
            }
        }
        Err(JsonValidationError::Truncated)
    }

    fn parse_number(&mut self) -> Result<(), JsonValidationError> {
        if self.bytes[self.pos] == b'-' {
            self.pos += 1;
            if self.pos >= self.bytes.len() {
                return Err(JsonValidationError::Truncated);
            }
        }
        match self.bytes[self.pos] {
            b'0' => self.pos += 1,
            b'1'..=b'9' => {
                self.pos += 1;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
            _ => return Err(JsonValidationError::InvalidJson),
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            if self.pos >= self.bytes.len() {
                return Err(JsonValidationError::Truncated);
            }
            if !self.bytes[self.pos].is_ascii_digit() {
                return Err(JsonValidationError::InvalidJson);
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            if self.pos >= self.bytes.len() {
                return Err(JsonValidationError::Truncated);
            }
            if !self.bytes[self.pos].is_ascii_digit() {
                return Err(JsonValidationError::InvalidJson);
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        Ok(())
    }
}
