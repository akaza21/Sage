use serde_json::{Map, Value};

use sage_core::limits::LIMITS;
use sage_core::text::truncate_utf8;

use crate::transport::{Frame, StructuralError};

use super::dense_preview::{TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview};

const MAX_KEY_BYTES: usize = LIMITS.wire.decoded_key_bytes as usize;

const MAX_DEPTH: usize = 16;
const MAX_ARRAY_ENTRIES: usize = 32;
const MAX_OBJECT_MEMBERS: usize = 64;
const MAX_NODES: usize = 4_096;
const MAX_STRING_BYTES: usize = 8_192;
const PREVIEW_BYTES: usize = MAX_STRING_BYTES - TRUNCATED_PAYLOAD_SUFFIX.len();
const PRUNED_KEY: &str = "_meta";

pub struct DenseSchema {
    protected_keys: &'static [&'static str],
    preview_keys: &'static [&'static str],
}

impl DenseSchema {
    pub const ACP: Self = Self {
        protected_keys: &[
            "jsonrpc",
            "id",
            "method",
            "sessionId",
            "sessionUpdate",
            "toolCallId",
            "kind",
            "status",
            "title",
            "type",
            "taskId",
            "agentId",
            "subagentId",
            "optionId",
            "modeId",
            "currentModeId",
            "configId",
        ],
        preview_keys: &["rawInput", "rawOutput"],
    };

    pub const CLAUDE: Self = Self {
        protected_keys: &[
            "type",
            "subtype",
            "request_id",
            "session_id",
            "uuid",
            "id",
            "name",
            "role",
            "stop_reason",
            "is_error",
            "tool_use_id",
            "tool_name",
        ],
        preview_keys: &["tool_use_result", "input"],
    };

    pub const CODEX: Self = Self {
        protected_keys: &[
            "jsonrpc", "id", "method", "threadId", "turnId", "itemId", "type", "status", "callId",
            "server", "tool", "command", "cwd", "path", "reason",
        ],
        preview_keys: &["arguments", "result", "structuredContent", "rawOutput"],
    };

    pub const PI: Self = Self {
        protected_keys: &[
            "id",
            "type",
            "command",
            "method",
            "success",
            "role",
            "stopReason",
            "errorMessage",
            "toolCallId",
            "toolName",
            "isError",
            "title",
        ],
        preview_keys: &["args", "result", "partialResult", "details"],
    };
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CompactReport {
    pub pruned_keys: usize,
    pub previewed_subtrees: usize,
}

/// Recursively compacts a parsed JSON value in place so that depth, array
/// length, object member count, key length, and total node count all stay
/// strictly bounded under `schema` (and `LIMITS.wire`) while preserving
/// dialect-protected correlation keys.
pub fn compact_dense_value(value: &mut Value, schema: &DenseSchema) -> CompactReport {
    let mut state = CompactState {
        schema,
        remaining_nodes: MAX_NODES,
        report: CompactReport::default(),
    };
    state.compact_node(value, 0, false);
    state.report
}

/// Parses and recursively compacts a `<= 1 MiB` frame that failed structural
/// validation with a density overflow (`error.is_density_overflow()`).
/// Syntax, duplicate-key, bad-`method`, oversize-number, batch, and
/// non-density errors — even when they appear after the dense subtree —
/// always return `None`, as does any compacted result that fails strict
/// transport validation or exceeds `LIMITS.wire.frame_bytes`.
pub fn compact_dense_frame(
    frame: &Frame,
    error: StructuralError,
    schema: &DenseSchema,
) -> Option<(Value, CompactReport)> {
    if !error.is_density_overflow() {
        return None;
    }
    let mut value = crate::transport::decode_relaxed_density(frame).ok()?;
    let report = compact_dense_value(&mut value, schema);
    let encoded = serde_json::to_vec(&value).ok()?;
    crate::transport::validate_transport_bytes(&encoded).ok()?;
    Some((value, report))
}

struct CompactState<'a> {
    schema: &'a DenseSchema,
    remaining_nodes: usize,
    report: CompactReport,
}

impl CompactState<'_> {
    fn compact_node(&mut self, value: &mut Value, depth: usize, protected: bool) {
        let keeps_children = self.remaining_nodes > 0 && depth < MAX_DEPTH;
        self.remaining_nodes = self.remaining_nodes.saturating_sub(1);
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
            Value::String(text) if protected || text.len() <= MAX_STRING_BYTES => {}
            Value::String(text) => mark_truncated(text),
            Value::Array(_) | Value::Object(_) if !keeps_children => self.preview(value),
            Value::Array(items) => {
                items.truncate(MAX_ARRAY_ENTRIES);
                for item in items {
                    self.compact_node(item, depth + 1, false);
                }
            }
            Value::Object(map) => self.compact_object(map, depth),
        }
    }

    fn compact_object(&mut self, map: &mut Map<String, Value>, depth: usize) {
        let mut previewed = Vec::new();
        let mut others = Vec::new();
        for (key, mut entry) in std::mem::take(map) {
            if self.schema.protected_keys.contains(&key.as_str()) {
                map.insert(key, entry);
            } else if key == PRUNED_KEY || key.len() > MAX_KEY_BYTES {
                self.report.pruned_keys += 1;
            } else if self.schema.preview_keys.contains(&key.as_str()) {
                let is_large = entry
                    .as_str()
                    .is_some_and(|text| text.len() > MAX_STRING_BYTES);
                if is_large || entry.is_array() || entry.is_object() {
                    self.preview(&mut entry);
                }
                previewed.push((key, entry));
            } else {
                others.push((key, entry));
            }
        }
        let room = MAX_OBJECT_MEMBERS.saturating_sub(map.len());
        map.extend(previewed.into_iter().chain(others).take(room));
        for (key, entry) in map {
            let protected = self.schema.protected_keys.contains(&key.as_str());
            self.compact_node(entry, depth + 1, protected);
        }
    }

    fn preview(&mut self, value: &mut Value) {
        let mut preview = String::new();
        write_bounded_json_preview(value, &mut preview, PREVIEW_BYTES);
        if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
            mark_truncated(&mut preview);
        }
        *value = Value::String(preview);
        self.report.previewed_subtrees += 1;
    }
}

fn mark_truncated(text: &mut String) {
    truncate_utf8(text, PREVIEW_BYTES);
    text.push_str(TRUNCATED_PAYLOAD_SUFFIX);
}
