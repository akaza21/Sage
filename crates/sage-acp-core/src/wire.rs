use std::fmt;

use serde::{
    Deserializer,
    de::{self, DeserializeSeed},
};
use serde_json::{Map, Number, Value};

use crate::transport::CommandWirePath;
use sage_core::limits::LIMITS;

mod structural;

pub use structural::StructuralError;

const TAG_DEPTH: &str = "depth";
const TAG_NODES: &str = "nodes";
const TAG_OBJECT_MEMBERS: &str = "object-members";
const TAG_ARRAY_ENTRIES: &str = "array-entries";
const TAG_DECODED_KEY: &str = "decoded-key";
const TAG_DUPLICATE_KEY: &str = "duplicate-key";
const TAG_METHOD_BYTES: &str = "method-bytes";
const TAG_METHOD_TYPE: &str = "method-type";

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
    let attempt = decode_value(raw, CommandWirePath::Other, config);
    let (value, deferred) = match attempt {
        Err(
            StructuralError::ArrayTooLarge
            | StructuralError::ObjectTooLarge
            | StructuralError::DecodedKeyTooLarge,
        ) if config.defer_scalars => decode_value(raw, catalog(), config)?,
        Err(StructuralError::ArrayTooLarge | StructuralError::ObjectTooLarge)
            if !config.defer_scalars =>
        {
            decode_value(raw, catalog(), config)?
        }
        Err(error) => return Err(error),
        Ok(decoded) => decoded,
    };
    if !value.is_object() {
        return Err(if raw.first() == Some(&b'[') {
            StructuralError::Batch
        } else {
            StructuralError::RootType
        });
    }
    match deferred {
        Some(error) => Err(error),
        None => Ok(value),
    }
}

fn validate_numeric_tokens(bytes: &[u8]) -> Result<(), StructuralError> {
    let limit = usize::try_from(LIMITS.wire.numeric_token_bytes).unwrap_or(usize::MAX);
    let mut index = 0;
    let mut quoted = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            quoted = true;
            index += 1;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < bytes.len()
                && !matches!(
                    bytes[index],
                    b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n'
                )
            {
                index += 1;
            }
            if index - start > limit {
                return Err(StructuralError::NumericTokenTooLarge);
            }
            continue;
        }
        index += 1;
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
    if text.starts_with(TAG_DEPTH) {
        StructuralError::Depth
    } else if text.starts_with(TAG_NODES) {
        StructuralError::Nodes
    } else if text.starts_with(TAG_OBJECT_MEMBERS) {
        StructuralError::ObjectTooLarge
    } else if text.starts_with(TAG_ARRAY_ENTRIES) {
        StructuralError::ArrayTooLarge
    } else if text.starts_with(TAG_DECODED_KEY) {
        StructuralError::DecodedKeyTooLarge
    } else if text.starts_with(TAG_DUPLICATE_KEY) {
        StructuralError::DuplicateKey
    } else if text.starts_with(TAG_METHOD_BYTES) {
        StructuralError::MethodTooLarge
    } else if text.starts_with(TAG_METHOD_TYPE) {
        StructuralError::MethodType
    } else {
        StructuralError::Syntax
    }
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

    fn container<E: de::Error>(&self) -> Result<(), E> {
        if self.method {
            return Err(E::custom(TAG_METHOD_TYPE));
        }
        if !self.config.relax_density && self.depth > LIMITS.wire.json_depth {
            return Err(E::custom(TAG_DEPTH));
        }
        Ok(())
    }

    fn scalar<E: de::Error>(&self, value: Value) -> Result<Value, E> {
        if self.method {
            return Err(E::custom(TAG_METHOD_TYPE));
        }
        Ok(value)
    }

    fn number<E: de::Error>(self, number: Number) -> Result<Value, E> {
        if self.method {
            return Err(E::custom(TAG_METHOD_TYPE));
        }
        if !self.config.check_raw_numeric_tokens
            && number.to_string().len() as u64 > LIMITS.wire.numeric_token_bytes
        {
            self.state.defer(StructuralError::NumericTokenTooLarge);
        }
        Ok(Value::Number(number))
    }
}

impl<'de> DeserializeSeed<'de> for Decoder<'_> {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        if !self.config.relax_density && self.depth > LIMITS.wire.json_depth {
            if self.config.defer_scalars {
                self.state.defer(StructuralError::Depth);
            } else {
                return Err(de::Error::custom(TAG_DEPTH));
            }
        }
        if !self.config.relax_density && self.count_node {
            self.state.nodes = self.state.nodes.saturating_add(1);
            if self.state.nodes > LIMITS.wire.json_nodes {
                if self.config.defer_scalars {
                    self.state.defer(StructuralError::Nodes);
                } else {
                    return Err(de::Error::custom(TAG_NODES));
                }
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

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.scalar(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.number(Number::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.number(Number::from(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        let number = Number::from_f64(value).ok_or_else(|| E::custom("non-finite JSON number"))?;
        self.number(number)
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if self.method && value.len() as u64 > LIMITS.wire.method_bytes {
            return Err(E::custom(TAG_METHOD_BYTES));
        }
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if self.method && value.len() as u64 > LIMITS.wire.method_bytes {
            return Err(E::custom(TAG_METHOD_BYTES));
        }
        Ok(Value::String(value))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.scalar(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.scalar(Value::Null)
    }

    fn visit_seq<A>(mut self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: de::SeqAccess<'de>,
    {
        self.container()?;
        let limit = self.path.array_limit();
        let mut values = Vec::with_capacity(sequence.size_hint().unwrap_or(0).min(limit as usize));
        let element = self.path.element();
        while let Some(value) = sequence.next_element_seed(self.child(element, false))? {
            if !self.config.relax_density && values.len() as u64 >= limit {
                return Err(de::Error::custom(TAG_ARRAY_ENTRIES));
            }
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A>(mut self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: de::MapAccess<'de>,
    {
        self.container()?;
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if !self.config.relax_density && values.len() as u64 >= self.path.member_limit() {
                return Err(de::Error::custom(TAG_OBJECT_MEMBERS));
            }
            if !self.config.relax_density && key.len() as u64 > LIMITS.wire.decoded_key_bytes {
                return Err(de::Error::custom(TAG_DECODED_KEY));
            }
            if values.contains_key(&key) {
                return Err(de::Error::custom(TAG_DUPLICATE_KEY));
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
    #[error("Claude ACP JSON object member count exceeded its limit")]
    ObjectMembers,
    #[error("Claude ACP JSON array entry count exceeded its limit")]
    ArrayEntries,
    #[error("Claude ACP decoded key exceeded its byte limit")]
    KeyBytes,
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
            StructuralError::ArrayTooLarge
            | StructuralError::DecodedKeyTooLarge
            | StructuralError::DuplicateKey
            | StructuralError::MethodTooLarge
            | StructuralError::MethodType
            | StructuralError::ObjectTooLarge
            | StructuralError::Syntax => Self::Json,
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
        let distinct = decode("{\"a\":{\"b\":1},\"c\":{\"b\":2}}").unwrap();
        assert_eq!(
            (distinct["a"]["b"].clone(), distinct["c"]["b"].clone()),
            (1.into(), 2.into())
        );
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
        let unclosed = format!("{{\"a\":{}", "[".repeat(depth + 10));
        assert_eq!(decode(&unclosed), Err(WireError::Depth));
        let beyond_the_parser_recursion_limit = format!("{{\"a\":{}", "[".repeat(500));
        assert_eq!(
            decode(&beyond_the_parser_recursion_limit),
            Err(WireError::Depth)
        );
        let quoted_brackets = format!("{{\"a\":\"{}\"}}", "[{".repeat(200));
        assert!(decode(&quoted_brackets).is_ok());
    }

    #[test]
    fn node_count_is_bounded_and_reported_after_the_root_type() {
        let nodes = LIMITS.wire.json_nodes as usize;
        assert!(decode(&frame_with_nodes(nodes)).is_ok());
        assert_eq!(decode(&frame_with_nodes(nodes + 1)), Err(WireError::Nodes));
        let rows = vec![format!("[{}]", zeros(500)); 33].join(",");
        assert_eq!(decode(&format!("[{rows}]")), Err(WireError::TopLevelObject));
    }

    #[test]
    fn the_first_deferred_violation_in_document_order_wins() {
        let depth = LIMITS.wire.json_depth as usize;
        let deep_scalar = format!("{}1{}", "[".repeat(depth - 1), "]".repeat(depth - 1));
        let deep_container = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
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
        assert_eq!(
            decode(&format!("{{{crowded_members},\"deep\":{deep_container}}}")),
            Err(WireError::Depth)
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

    #[test]
    fn numbers_keep_their_decoded_values() {
        let decoded =
            decode("{\"n\":-9223372036854775808,\"u\":18446744073709551615,\"f\":-12.5e3}")
                .unwrap();
        assert_eq!(decoded["n"].as_i64(), Some(i64::MIN));
        assert_eq!(decoded["u"].as_u64(), Some(u64::MAX));
        assert_eq!(decoded["f"].as_f64(), Some(-12_500.0));
        let long = decode(&format!("{{\"big\":{}}}", "9".repeat(80))).unwrap();
        assert!(long["big"].is_f64());
    }

    #[test]
    fn repeated_decodes_share_no_budget() {
        let crowded = frame_with_nodes(LIMITS.wire.json_nodes as usize + 1);
        let fits = frame_with_nodes(LIMITS.wire.json_nodes as usize);
        for _ in 0..2 {
            assert_eq!(decode(&crowded), Err(WireError::Nodes));
            assert!(decode(&fits).is_ok());
        }
    }
}
