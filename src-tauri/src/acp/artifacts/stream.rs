use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use sage_db::artifacts::MAX_CONTENT_BYTES;
use serde_json::Value;

use super::mcp_tools::ArtifactCapability;
pub(crate) use super::partial_json::{
    canonical_artifact_tool_name, clip_utf8_bytes, compute_diff_focus,
    extract_active_block_excerpt, extract_partial_json_bool, extract_partial_json_string,
};
use super::types::{ArtifactKindDto, ArtifactStreamEventV1};

const MAX_CONCURRENT_STREAMS: usize = 4;
const MAX_STREAM_BUFFER_BYTES: usize = MAX_CONTENT_BYTES + 16 * 1024;
const STREAM_THROTTLE: Duration = Duration::from_millis(80);

struct ActiveStream {
    tool_name: &'static str,
    raw_json: String,
    base_content: Option<String>,
    last_emit: Option<Instant>,
    last_content_len: usize,
    emitted_once: bool,
}

#[derive(Default)]
pub(crate) struct ArtifactStreamTracker {
    active: BTreeMap<String, ActiveStream>,
}

impl ArtifactStreamTracker {
    pub(crate) fn start_tool(&mut self, tool_call_id: &str, tool_name: &str) -> bool {
        let Some(canonical) = canonical_artifact_tool_name(tool_name) else {
            return false;
        };
        if self.active.len() >= MAX_CONCURRENT_STREAMS && !self.active.contains_key(tool_call_id) {
            return false;
        }
        self.active.insert(
            tool_call_id.to_owned(),
            ActiveStream {
                tool_name: canonical,
                raw_json: String::new(),
                base_content: None,
                last_emit: None,
                last_content_len: 0,
                emitted_once: false,
            },
        );
        true
    }

    pub(crate) fn push_json_delta(
        &mut self,
        tool_call_id: &str,
        partial_json: &str,
        capability: Option<&dyn ArtifactCapability>,
    ) {
        let Some(entry) = self.active.get_mut(tool_call_id) else {
            return;
        };
        if entry.raw_json.len().saturating_add(partial_json.len()) > MAX_STREAM_BUFFER_BYTES {
            return;
        }
        entry.raw_json.push_str(partial_json);
        let Some(capability) = capability else {
            return;
        };
        let now = Instant::now();
        let throttled = entry
            .last_emit
            .is_some_and(|prev| now.duration_since(prev) < STREAM_THROTTLE);
        if throttled && entry.emitted_once {
            return;
        }
        Self::emit_from_raw(tool_call_id, entry, capability, true, now);
    }

    pub(crate) fn finish_tool(
        &mut self,
        tool_call_id: &str,
        capability: Option<&dyn ArtifactCapability>,
    ) {
        let Some(mut entry) = self.active.remove(tool_call_id) else {
            return;
        };
        if let Some(capability) = capability
            && !entry.raw_json.is_empty()
        {
            Self::emit_from_raw(tool_call_id, &mut entry, capability, true, Instant::now());
        }
    }

    pub(crate) fn observe_raw_input(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        raw_input: &Value,
        capability: Option<&dyn ArtifactCapability>,
    ) {
        let Some(canonical) = canonical_artifact_tool_name(tool_name) else {
            return;
        };
        let Some(capability) = capability else {
            return;
        };
        let Some(object) = raw_input.as_object() else {
            return;
        };
        if !self.active.contains_key(tool_call_id) && !self.start_tool(tool_call_id, canonical) {
            return;
        }
        let Some(entry) = self.active.get_mut(tool_call_id) else {
            return;
        };
        let now = Instant::now();
        if entry.emitted_once
            && entry
                .last_emit
                .is_some_and(|prev| now.duration_since(prev) < STREAM_THROTTLE)
        {
            return;
        }
        let explicit_id = object
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let summary = object
            .get("summary")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let kind = object
            .get("kind")
            .and_then(Value::as_str)
            .and_then(parse_kind_dto);
        let open = object.get("open").and_then(Value::as_bool).unwrap_or(true);
        let preview = if canonical == "sage_patch_artifact" {
            Self::preview_patch(
                entry,
                explicit_id.as_deref(),
                object.get("find").and_then(Value::as_str),
                object.get("replace").and_then(Value::as_str),
                object.get("append").and_then(Value::as_str),
                capability,
            )
        } else {
            object.get("content").and_then(Value::as_str).map(|c| {
                let clipped = clip_utf8_bytes(c, MAX_CONTENT_BYTES);
                let offset = clipped.len();
                let excerpt = extract_active_block_excerpt(&clipped, offset.saturating_sub(1));
                (clipped, offset, excerpt)
            })
        };
        let Some((content, offset, excerpt)) = preview else {
            return;
        };
        Self::dispatch_stream(
            tool_call_id,
            entry,
            capability,
            StreamEmitPayload {
                explicit_id,
                title,
                kind,
                summary,
                content,
                offset,
                excerpt,
                streaming: true,
                open,
            },
            now,
        );
    }

    pub(crate) fn clear(&mut self) {
        self.active.clear();
    }

    fn emit_from_raw(
        tool_call_id: &str,
        entry: &mut ActiveStream,
        capability: &dyn ArtifactCapability,
        streaming: bool,
        now: Instant,
    ) {
        let explicit_id = extract_partial_json_string(&entry.raw_json, "id")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let title = extract_partial_json_string(&entry.raw_json, "title");
        let summary = extract_partial_json_string(&entry.raw_json, "summary");
        let kind = extract_partial_json_string(&entry.raw_json, "kind")
            .as_deref()
            .and_then(parse_kind_dto);
        let open = extract_partial_json_bool(&entry.raw_json, "open").unwrap_or(true);
        let preview = if entry.tool_name == "sage_patch_artifact" {
            let find = extract_partial_json_string(&entry.raw_json, "find");
            let replace = extract_partial_json_string(&entry.raw_json, "replace");
            let append = extract_partial_json_string(&entry.raw_json, "append");
            Self::preview_patch(
                entry,
                explicit_id.as_deref(),
                find.as_deref(),
                replace.as_deref(),
                append.as_deref(),
                capability,
            )
        } else {
            extract_partial_json_string(&entry.raw_json, "content").map(|content| {
                let clipped = clip_utf8_bytes(&content, MAX_CONTENT_BYTES);
                let offset = clipped.len();
                let excerpt = extract_active_block_excerpt(&clipped, offset.saturating_sub(1));
                (clipped, offset, excerpt)
            })
        };
        let Some((content, offset, excerpt)) = preview else {
            return;
        };
        Self::dispatch_stream(
            tool_call_id,
            entry,
            capability,
            StreamEmitPayload {
                explicit_id,
                title,
                kind,
                summary,
                content,
                offset,
                excerpt,
                streaming,
                open,
            },
            now,
        );
    }

    fn dispatch_stream(
        tool_call_id: &str,
        entry: &mut ActiveStream,
        capability: &dyn ArtifactCapability,
        payload: StreamEmitPayload,
        now: Instant,
    ) {
        if payload.content.is_empty() && payload.title.as_deref().is_none_or(str::is_empty) {
            return;
        }
        if entry.emitted_once && payload.content.len() == entry.last_content_len {
            return;
        }
        let artifact_id = payload
            .explicit_id
            .unwrap_or_else(|| format!("stream:{tool_call_id}"));
        entry.last_emit = Some(now);
        entry.last_content_len = payload.content.len();
        entry.emitted_once = true;
        capability.emit_stream(ArtifactStreamEventV1 {
            project_id: String::new(),
            chat_id: String::new(),
            artifact_id,
            tool_call_id: tool_call_id.to_owned(),
            title: payload.title,
            kind: payload.kind,
            summary: payload.summary,
            content: payload.content,
            harness_label: None,
            active_block_text: payload.excerpt,
            active_section_offset: Some(payload.offset),
            streaming: payload.streaming,
            open: payload.open,
        });
    }

    fn preview_patch(
        entry: &mut ActiveStream,
        artifact_id: Option<&str>,
        find: Option<&str>,
        replace: Option<&str>,
        append: Option<&str>,
        capability: &dyn ArtifactCapability,
    ) -> Option<(String, usize, Option<String>)> {
        let id = artifact_id?;
        if entry.base_content.is_none() {
            entry.base_content = capability.read_latest_content(id);
        }
        let base = entry.base_content.as_deref()?;
        if let (Some(needle), Some(replacement)) = (find.filter(|s| !s.is_empty()), replace)
            && let Some(pos) = base.find(needle)
        {
            let mut next = String::with_capacity(base.len() + replacement.len());
            next.push_str(&base[..pos]);
            next.push_str(replacement);
            next.push_str(&base[pos + needle.len()..]);
            let clipped = clip_utf8_bytes(&next, MAX_CONTENT_BYTES);
            let active_end = (pos + replacement.len()).min(clipped.len());
            let excerpt = extract_active_block_excerpt(&clipped, active_end.saturating_sub(1));
            return Some((clipped, pos, excerpt));
        }
        if let Some(extra) = append.filter(|s| !s.is_empty()) {
            let mut next = String::with_capacity(base.len() + extra.len() + 2);
            next.push_str(base);
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            let pos = next.len();
            next.push_str(extra);
            let clipped = clip_utf8_bytes(&next, MAX_CONTENT_BYTES);
            let excerpt = extract_active_block_excerpt(&clipped, clipped.len().saturating_sub(1));
            return Some((clipped, pos, excerpt));
        }
        None
    }
}

struct StreamEmitPayload {
    explicit_id: Option<String>,
    title: Option<String>,
    kind: Option<ArtifactKindDto>,
    summary: Option<String>,
    content: String,
    offset: usize,
    excerpt: Option<String>,
    streaming: bool,
    open: bool,
}

fn parse_kind_dto(raw: &str) -> Option<ArtifactKindDto> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "markdown" => Some(ArtifactKindDto::Markdown),
        "diagram" => Some(ArtifactKindDto::Diagram),
        "html" => Some(ArtifactKindDto::Html),
        _ => None,
    }
}
