use std::fmt;

use serde::{
    Deserializer,
    de::{self, DeserializeSeed},
};
use serde_json::{Map, Number, Value};

use crate::transport::CommandWirePath;
use sage_core::limits::LIMITS;

mod json_text;
mod structural;

pub(crate) use json_text::{scalar_end, string_end};
pub use structural::StructuralError;

#[derive(Clone, Copy)]
pub(crate) struct StrictDecodeConfig {
    pub root_depth: u64,
    pub count_root_node: bool,
    pub check_method: bool,
    pub defer_scalars: bool,
    pub check_raw_numeric_tokens: bool,
    pub relax_density: bool,
}

const WIRE_CONFIG: StrictDecodeConfig = StrictDecodeConfig {
    root_depth: 1,
    count_root_node: true,
    check_method: false,
    defer_scalars: true,
    check_raw_numeric_tokens: false,
    relax_density: false,
};

pub fn decode_frame(raw: &[u8]) -> Result<Value, WireError> {
    decode_frame_with_catalog(raw, || CommandWirePath::for_frame(raw))
}

pub fn decode_frame_with_catalog(
    raw: &[u8],
    catalog: impl FnOnce() -> CommandWirePath,
) -> Result<Value, WireError> {
    if raw.is_empty() || raw.len() as u64 > LIMITS.wire.frame_bytes || raw.contains(&0) {
        return Err(WireError::ByteLimitOrNul);
    }
    std::str::from_utf8(raw).map_err(|_| WireError::Utf8)?;
    decode_strict_with_catalog(raw, WIRE_CONFIG, catalog).map_err(WireError::from_structural)
}

pub(crate) fn decode_strict_with_catalog(
    raw: &[u8],
    config: StrictDecodeConfig,
    catalog: impl FnOnce() -> CommandWirePath,
) -> Result<Value, StructuralError> {
    if config.check_raw_numeric_tokens {
        validate_numeric_tokens(raw)?;
    }
    let (value, deferred) = match decode_value(raw, CommandWirePath::Other, config) {
        Err(StructuralError::ArrayTooLarge | StructuralError::ObjectTooLarge) => {
            decode_value(raw, catalog(), config)?
        }
        Err(StructuralError::DecodedKeyTooLarge) if config.defer_scalars => {
            decode_value(raw, catalog(), config)?
        }
        decoded => decoded?,
    };
    if !value.is_object() {
        return Err(if raw.first() == Some(&b'[') {
            StructuralError::Batch
        } else {
            StructuralError::RootType
        });
    }
    deferred.map_or(Ok(value), Err)
}

fn validate_numeric_tokens(bytes: &[u8]) -> Result<(), StructuralError> {
    let limit = usize::try_from(LIMITS.wire.numeric_token_bytes).unwrap_or(usize::MAX);
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        index = match byte {
            b'"' => string_end(bytes, index).unwrap_or(bytes.len()),
            b'-' | b'0'..=b'9' => {
                let end = scalar_end(bytes, index);
                if end - index > limit {
                    return Err(StructuralError::NumericTokenTooLarge);
                }
                end
            }
            _ => index + 1,
        };
    }
    Ok(())
}

fn decode_value(
    raw: &[u8],
    path: CommandWirePath,
    config: StrictDecodeConfig,
) -> Result<(Value, Option<StructuralError>), StructuralError> {
    let mut state = DecodeState::default();
    let mut deserializer = serde_json::Deserializer::from_slice(raw);
    let decoded = Decoder {
        state: &mut state,
        depth: config.root_depth,
        method: false,
        count_node: config.count_root_node,
        path,
        config,
    }
    .deserialize(&mut deserializer)
    .and_then(|value| deserializer.end().map(|()| value));
    match decoded {
        Ok(value) => Ok((value, state.deferred)),
        Err(error) => Err(map_structural_error(error)),
    }
}

fn map_structural_error(error: serde_json::Error) -> StructuralError {
    let text = error.to_string();
    StructuralError::RAISED_WHILE_DECODING
        .into_iter()
        .find(|raised| text.starts_with(raised.diagnostic_label()))
        .unwrap_or(StructuralError::Syntax)
}

fn raise<E: de::Error>(error: StructuralError) -> E {
    E::custom(error.diagnostic_label())
}

#[derive(Default)]
struct DecodeState {
    nodes: u64,
    deferred: Option<StructuralError>,
}

impl DecodeState {
    fn defer(&mut self, error: StructuralError) {
        self.deferred.get_or_insert(error);
    }
}

struct Decoder<'a> {
    state: &'a mut DecodeState,
    depth: u64,
    method: bool,
    count_node: bool,
    path: CommandWirePath,
    config: StrictDecodeConfig,
}

impl Decoder<'_> {
    fn child(&mut self, path: CommandWirePath, method: bool) -> Decoder<'_> {
        Decoder {
            state: self.state,
            depth: self.depth + 1,
            method,
            count_node: true,
            path,
            config: self.config,
        }
    }

    fn not_method<E: de::Error>(&self) -> Result<(), E> {
        if self.method {
            return Err(raise(StructuralError::MethodType));
        }
        Ok(())
    }

    fn container<E: de::Error>(&self) -> Result<(), E> {
        self.not_method()?;
        if self.over(self.depth, LIMITS.wire.json_depth) {
            return Err(raise(StructuralError::Depth));
        }
        Ok(())
    }

    fn over(&self, size: u64, limit: u64) -> bool {
        !self.config.relax_density && size > limit
    }

    fn number<E: de::Error>(self, number: Number) -> Result<Value, E> {
        self.not_method()?;
        if !self.config.check_raw_numeric_tokens
            && number.to_string().len() as u64 > LIMITS.wire.numeric_token_bytes
        {
            self.state.defer(StructuralError::NumericTokenTooLarge);
        }
        Ok(Value::Number(number))
    }

    fn defer_or_raise<E: de::Error>(&mut self, error: StructuralError) -> Result<(), E> {
        if !self.config.defer_scalars {
            return Err(raise(error));
        }
        self.state.defer(error);
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for Decoder<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(mut self, deserializer: D) -> Result<Value, D::Error> {
        if self.over(self.depth, LIMITS.wire.json_depth) {
            self.defer_or_raise(StructuralError::Depth)?;
        }
        if self.count_node {
            self.state.nodes += 1;
            if self.over(self.state.nodes, LIMITS.wire.json_nodes) {
                self.defer_or_raise(StructuralError::Nodes)?;
            }
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> de::Visitor<'de> for Decoder<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a bounded JSON value without duplicate decoded keys")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        self.not_method()?;
        Ok(Value::Bool(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        self.number(Number::from(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        self.number(Number::from(value))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        self.number(Number::from_f64(value).ok_or_else(|| E::custom("non-finite JSON number"))?)
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        if self.method && value.len() as u64 > LIMITS.wire.method_bytes {
            return Err(raise(StructuralError::MethodTooLarge));
        }
        Ok(Value::String(value.to_owned()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        self.not_method()?;
        Ok(Value::Null)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(mut self, mut sequence: A) -> Result<Value, A::Error> {
        self.container()?;
        let limit = self.path.array_limit();
        let mut values = Vec::new();
        let element = self.path.element();
        while let Some(value) = sequence.next_element_seed(self.child(element, false))? {
            values.push(value);
            if self.over(values.len() as u64, limit) {
                return Err(raise(StructuralError::ArrayTooLarge));
            }
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: de::MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        self.container()?;
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if self.over(values.len() as u64 + 1, self.path.member_limit()) {
                return Err(raise(StructuralError::ObjectTooLarge));
            }
            if self.over(key.len() as u64, LIMITS.wire.decoded_key_bytes) {
                return Err(raise(StructuralError::DecodedKeyTooLarge));
            }
            if values.contains_key(&key) {
                return Err(raise(StructuralError::DuplicateKey));
            }
            let is_method =
                self.config.check_method && self.depth == self.config.root_depth && key == "method";
            let path = self.path.child(&key);
            let value = map.next_value_seed(self.child(path, is_method))?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("Claude ACP frame is empty, oversized, or contains NUL")]
    ByteLimitOrNul,
    #[error("Claude ACP frame is not UTF-8")]
    Utf8,
    #[error("Claude ACP frame is not one valid JSON value")]
    Json,
    #[error("Claude ACP frame must be one object")]
    TopLevelObject,
    #[error("Claude ACP JSON depth exceeded its limit")]
    Depth,
    #[error("Claude ACP JSON node count exceeded its limit")]
    Nodes,
    #[error("Claude ACP numeric token exceeded its byte limit")]
    NumericBytes,
}

impl WireError {
    fn from_structural(error: StructuralError) -> Self {
        match error {
            StructuralError::Depth => Self::Depth,
            StructuralError::Nodes => Self::Nodes,
            StructuralError::NumericTokenTooLarge => Self::NumericBytes,
            StructuralError::Batch | StructuralError::RootType => Self::TopLevelObject,
            _ => Self::Json,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(open: &str, close: &str, levels: usize, inner: &str) -> String {
        format!(
            "{{\"a\":{}{inner}{}}}",
            open.repeat(levels),
            close.repeat(levels)
        )
    }

    fn zeros(count: usize) -> String {
        vec!["0"; count].join(",")
    }

    fn frame_with_nodes(total: usize) -> String {
        let mut remaining = total - 1;
        let mut members = Vec::new();
        while remaining > 0 {
            let elements = (remaining - 1).min(500);
            members.push(format!("\"k{}\":[{}]", members.len(), zeros(elements)));
            remaining -= elements + 1;
        }
        format!("{{{}}}", members.join(","))
    }

    fn decode(raw: &str) -> Result<Value, WireError> {
        decode_frame(raw.as_bytes())
    }

    #[test]
    fn envelope_bytes_encoding_syntax_and_root_type_are_enforced() {
        assert_eq!(decode_frame(b""), Err(WireError::ByteLimitOrNul));
        assert_eq!(
            decode_frame(b"{\"a\":\"\x00\"}"),
            Err(WireError::ByteLimitOrNul)
        );
        let oversized = vec![b' '; LIMITS.wire.frame_bytes as usize + 1];
        assert_eq!(decode_frame(&oversized), Err(WireError::ByteLimitOrNul));
        assert_eq!(decode_frame(b"{\"a\":\"\xff\"}"), Err(WireError::Utf8));
        for root in ["[1]", "1", "\"s\"", "null", "[]"] {
            assert_eq!(decode(root), Err(WireError::TopLevelObject), "{root}");
        }
        for malformed in ["{", "{} x", "{\"a\":NaN}", "{\"a\":1,}", "{'a':1}", "{}{}"] {
            assert_eq!(decode(malformed), Err(WireError::Json), "{malformed}");
        }
        assert_eq!(decode("  {\"a\":[true,null]}\n").unwrap()["a"][0], true);
    }

    #[test]
    fn a_duplicate_key_is_rejected_at_any_depth() {
        for raw in [
            "{\"a\":1,\"a\":2}",
            "{\"a\":{\"b\":1,\"b\":1}}",
            "{\"a\":[{\"k\":null,\"k\":null}]}",
            "{\"a\":\"x\",\"\\u0061\":\"y\"}",
        ] {
            assert_eq!(decode(raw), Err(WireError::Json), "{raw}");
        }
        assert!(decode("{\"a\":{\"b\":1},\"c\":{\"b\":2}}").is_ok());
    }

    #[test]
    fn nesting_is_bounded_for_containers_and_scalars() {
        let depth = LIMITS.wire.json_depth as usize;
        assert!(decode(&nested("[", "]", depth - 1, "")).is_ok());
        assert_eq!(decode(&nested("[", "]", depth, "")), Err(WireError::Depth));
        assert!(decode(&nested("[", "]", depth - 2, "1")).is_ok());
        assert_eq!(
            decode(&nested("[", "]", depth - 1, "1")),
            Err(WireError::Depth)
        );
        assert_eq!(
            decode(&nested("{\"k\":", "}", depth, "1")),
            Err(WireError::Depth)
        );
        let beyond_the_parser_recursion_limit = format!("{{\"a\":{}", "[".repeat(500));
        assert_eq!(
            decode(&beyond_the_parser_recursion_limit),
            Err(WireError::Depth)
        );
        let quoted_brackets = format!("{{\"a\":\"{}\"}}", "[{".repeat(200));
        assert!(decode(&quoted_brackets).is_ok());
    }

    #[test]
    fn node_count_is_bounded() {
        let nodes = LIMITS.wire.json_nodes as usize;
        assert!(decode(&frame_with_nodes(nodes)).is_ok());
        assert_eq!(decode(&frame_with_nodes(nodes + 1)), Err(WireError::Nodes));
    }

    #[test]
    fn the_first_deferred_violation_in_document_order_wins() {
        let depth = LIMITS.wire.json_depth as usize;
        let deep_scalar = format!("{}1{}", "[".repeat(depth - 1), "]".repeat(depth - 1));
        let crowded = frame_with_nodes(LIMITS.wire.json_nodes as usize + 1);
        let crowded_members = &crowded[1..crowded.len() - 1];
        assert_eq!(
            decode(&format!("{{\"deep\":{deep_scalar},{crowded_members}}}")),
            Err(WireError::Depth)
        );
        assert_eq!(
            decode(&format!("{{{crowded_members},\"deep\":{deep_scalar}}}")),
            Err(WireError::Nodes)
        );
        assert_eq!(
            decode(&format!("{{\"deep\":{deep_scalar},\"a\":1,\"a\":2}}")),
            Err(WireError::Json)
        );
    }

    #[test]
    fn collection_limits_fall_back_to_the_catalog_path_only_when_exceeded() {
        let entries = LIMITS.wire.array_entries as usize;
        assert!(decode(&format!("{{\"a\":[{}]}}", zeros(entries))).is_ok());
        assert_eq!(
            decode(&format!("{{\"a\":[{}]}}", zeros(entries + 1))),
            Err(WireError::Json)
        );
        let commands = format!(
            "{{\"type\":\"response\",\"command\":\"get_commands\",\"success\":true,\"data\":{{\"commands\":[{}]}}}}",
            zeros(entries + 1)
        );
        let decoded = decode(&commands).unwrap();
        assert_eq!(
            decoded["data"]["commands"].as_array().unwrap().len(),
            entries + 1
        );
        let mut consulted = false;
        let small = decode_frame_with_catalog(b"{\"a\":[0]}", || {
            consulted = true;
            CommandWirePath::Other
        });
        assert!(small.is_ok() && !consulted);
        let wide = format!("{{\"a\":[{}]}}", zeros(entries + 1));
        let unread = decode_frame_with_catalog(wide.as_bytes(), || CommandWirePath::Unread);
        assert_eq!(unread.unwrap()["a"].as_array().unwrap().len(), entries + 1);
        let members = LIMITS.wire.object_members as usize;
        let object = |count: usize| {
            let fields: Vec<String> = (0..count).map(|index| format!("\"m{index}\":0")).collect();
            format!("{{\"a\":{{{}}}}}", fields.join(","))
        };
        assert!(decode(&object(members)).is_ok());
        assert_eq!(decode(&object(members + 1)), Err(WireError::Json));
        let key = |bytes: usize| format!("{{\"{}\":0}}", "k".repeat(bytes));
        let key_limit = LIMITS.wire.decoded_key_bytes as usize;
        assert!(decode(&key(key_limit)).is_ok());
        assert_eq!(decode(&key(key_limit + 1)), Err(WireError::Json));
    }
}
