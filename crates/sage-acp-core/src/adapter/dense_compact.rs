use serde_json::{Map, Value};

use sage_core::limits::LIMITS;

use crate::transport::{Frame, StructuralError};

use super::dense_preview::{TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview};

const MAX_KEY_BYTES: usize = LIMITS.wire.decoded_key_bytes as usize;

/// Dialect-configurable schema for recursive structural compaction of dense
/// `<= 1 MiB` JSON frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DenseSchema {
    /// Keys that must never be dropped, pruned, or have scalar string values
    /// truncated (correlation and dispatch fields).
    pub protected_keys: &'static [&'static str],
    /// Keys whose complex or oversized values are collapsed straight into a
    /// bounded JSON preview string instead of spending the recursive node budget.
    pub preview_keys: &'static [&'static str],
    /// Non-essential metadata keys removed completely during compaction.
    pub prune_keys: &'static [&'static str],
    /// Maximum nesting depth kept before collapsing subtrees into a preview.
    pub max_depth: usize,
    /// Maximum array entries retained at any depth.
    pub max_array_entries: usize,
    /// Maximum object members retained at any depth.
    pub max_object_members: usize,
    /// Total node budget across the compacted tree.
    pub max_nodes: usize,
    /// Maximum byte length of any compacted/previewed string leaf.
    pub max_string_bytes: usize,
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
        prune_keys: &["_meta"],
        max_depth: 16,
        max_array_entries: 32,
        max_object_members: 64,
        max_nodes: 4_096,
        max_string_bytes: 8_192,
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
        prune_keys: &["_meta"],
        max_depth: 16,
        max_array_entries: 32,
        max_object_members: 64,
        max_nodes: 4_096,
        max_string_bytes: 8_192,
    };

    pub const CODEX: Self = Self {
        protected_keys: &[
            "jsonrpc", "id", "method", "threadId", "turnId", "itemId", "type", "status", "callId",
            "server", "tool", "command", "cwd", "path", "reason",
        ],
        preview_keys: &["arguments", "result", "structuredContent", "rawOutput"],
        prune_keys: &["_meta"],
        max_depth: 16,
        max_array_entries: 32,
        max_object_members: 64,
        max_nodes: 4_096,
        max_string_bytes: 8_192,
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
        prune_keys: &["_meta"],
        max_depth: 16,
        max_array_entries: 32,
        max_object_members: 64,
        max_nodes: 4_096,
        max_string_bytes: 8_192,
    };

    fn is_protected(&self, key: &str) -> bool {
        self.protected_keys.contains(&key)
    }

    fn is_preview(&self, key: &str) -> bool {
        self.preview_keys.contains(&key)
    }

    fn is_pruned(&self, key: &str) -> bool {
        self.prune_keys.contains(&key)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CompactReport {
    pub compacted: bool,
    pub pruned_keys: usize,
    pub truncated_arrays: usize,
    pub truncated_objects: usize,
    pub previewed_subtrees: usize,
    pub truncated_strings: usize,
}

/// Recursively compacts a parsed JSON value in place so that depth, array
/// length, object member count, key length, and total node count all stay
/// strictly bounded under `schema` (and `LIMITS.wire`) while preserving
/// dialect-protected correlation keys.
pub fn compact_dense_value(value: &mut Value, schema: &DenseSchema) -> CompactReport {
    let mut state = CompactState {
        schema,
        remaining_nodes: schema.max_nodes,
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
    fn take_node(&mut self) -> bool {
        if self.remaining_nodes == 0 {
            return false;
        }
        self.remaining_nodes -= 1;
        true
    }

    fn compact_node(&mut self, value: &mut Value, depth: usize, protected: bool) {
        let within_budget = self.take_node();
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
            Value::String(text) => {
                if !protected && text.len() > self.schema.max_string_bytes {
                    truncate_string_in_place(text, self.schema.max_string_bytes);
                    self.report.compacted = true;
                    self.report.truncated_strings += 1;
                }
            }
            Value::Array(items) => {
                if !within_budget || depth >= self.schema.max_depth {
                    *value = Value::String(preview_value(value, self.schema.max_string_bytes));
                    self.report.compacted = true;
                    self.report.previewed_subtrees += 1;
                    return;
                }
                if items.len() > self.schema.max_array_entries {
                    items.truncate(self.schema.max_array_entries);
                    self.report.compacted = true;
                    self.report.truncated_arrays += 1;
                }
                for item in items.iter_mut() {
                    self.compact_node(item, depth + 1, false);
                }
            }
            Value::Object(map) => {
                if !within_budget || depth >= self.schema.max_depth {
                    *value = Value::String(preview_value(value, self.schema.max_string_bytes));
                    self.report.compacted = true;
                    self.report.previewed_subtrees += 1;
                    return;
                }
                self.compact_object(map, depth);
            }
        }
    }

    fn compact_object(&mut self, map: &mut Map<String, Value>, depth: usize) {
        let mut kept = Map::new();
        let mut previewed = Vec::new();
        let mut overflow = Vec::new();
        let original = std::mem::take(map);

        for (key, mut entry) in original {
            let protected = self.schema.is_protected(&key);
            if !protected && (self.schema.is_pruned(&key) || key.len() > MAX_KEY_BYTES) {
                self.report.compacted = true;
                self.report.pruned_keys += 1;
                continue;
            }
            let is_preview = !protected && self.schema.is_preview(&key);
            if is_preview && needs_preview(&entry, self.schema) {
                entry = Value::String(preview_value(&entry, self.schema.max_string_bytes));
                self.report.compacted = true;
                self.report.previewed_subtrees += 1;
            }
            if protected {
                kept.insert(key, entry);
            } else if is_preview {
                previewed.push((key, entry));
            } else {
                overflow.push((key, entry));
            }
        }

        let mut remaining_slots = self.schema.max_object_members.saturating_sub(kept.len());
        if previewed.len() > remaining_slots {
            previewed.truncate(remaining_slots);
            self.report.compacted = true;
            self.report.truncated_objects += 1;
        }
        remaining_slots = remaining_slots.saturating_sub(previewed.len());
        for (key, entry) in previewed {
            kept.insert(key, entry);
        }
        if overflow.len() > remaining_slots {
            overflow.truncate(remaining_slots);
            self.report.compacted = true;
            self.report.truncated_objects += 1;
        }
        for (key, entry) in overflow {
            kept.insert(key, entry);
        }

        for (key, entry) in kept.iter_mut() {
            let protected = self.schema.is_protected(key);
            self.compact_node(entry, depth + 1, protected);
        }
        *map = kept;
    }
}

fn needs_preview(value: &Value, schema: &DenseSchema) -> bool {
    match value {
        Value::Array(_) | Value::Object(_) => true,
        Value::String(text) => text.len() > schema.max_string_bytes,
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn preview_value(value: &Value, max_bytes: usize) -> String {
    let inner_budget = max_bytes.saturating_sub(TRUNCATED_PAYLOAD_SUFFIX.len());
    let mut out = String::new();
    write_bounded_json_preview(value, &mut out, inner_budget);
    if !out.ends_with(TRUNCATED_PAYLOAD_SUFFIX) && max_bytes >= TRUNCATED_PAYLOAD_SUFFIX.len() {
        truncate_utf8_prefix(&mut out, inner_budget);
        out.push_str(TRUNCATED_PAYLOAD_SUFFIX);
    } else if out.len() > max_bytes {
        truncate_string_in_place(&mut out, max_bytes);
    }
    out
}

fn truncate_string_in_place(text: &mut String, max_bytes: usize) {
    if text.len() <= max_bytes {
        return;
    }
    if max_bytes <= TRUNCATED_PAYLOAD_SUFFIX.len() {
        truncate_utf8_prefix(text, max_bytes);
        return;
    }
    truncate_utf8_prefix(text, max_bytes - TRUNCATED_PAYLOAD_SUFFIX.len());
    text.push_str(TRUNCATED_PAYLOAD_SUFFIX);
}

fn truncate_utf8_prefix(text: &mut String, max_bytes: usize) {
    let mut end = text.len().min(max_bytes);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

#[cfg(test)]
#[path = "dense_compact_tests.rs"]
mod tests;
