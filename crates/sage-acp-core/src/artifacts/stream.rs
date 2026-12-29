use std::borrow::Cow;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use sage_core::artifacts::{ArtifactKind, MAX_CONTENT_BYTES};
use sage_core::text::clip_utf8;
use serde_json::{Map, Value};

pub use super::partial_json::canonical_artifact_tool_name;
use super::partial_json::read_unfinished_object;
use crate::host_tools::{ArtifactCapability, UnsavedArtifact};

const MAX_CONCURRENT_STREAMS: usize = 4;
const MAX_STREAM_BUFFER_BYTES: usize = MAX_CONTENT_BYTES + 16 * 1024;
const STREAM_THROTTLE: Duration = Duration::from_millis(80);

struct ActiveStream {
    tool_name: &'static str,
    raw_json: String,
    last_shown: Option<(Instant, usize)>,
}

#[derive(Default)]
pub struct ArtifactStreamTracker {
    active: BTreeMap<String, ActiveStream>,
}

impl ArtifactStreamTracker {
    pub fn start_tool(&mut self, tool_call_id: &str, tool_name: &str) -> bool {
        let Some(tool_name) = canonical_artifact_tool_name(tool_name) else {
            return false;
        };
        if self.active.len() >= MAX_CONCURRENT_STREAMS && !self.active.contains_key(tool_call_id) {
            return false;
        }
        let stream = ActiveStream {
            tool_name,
            raw_json: String::new(),
            last_shown: None,
        };
        self.active.insert(tool_call_id.to_owned(), stream);
        true
    }

    pub fn push_json_delta(
        &mut self,
        tool_call_id: &str,
        partial_json: &str,
        capability: Option<&dyn ArtifactCapability>,
    ) {
        let Some(stream) = self.active.get_mut(tool_call_id) else {
            return;
        };
        if stream.raw_json.len().saturating_add(partial_json.len()) > MAX_STREAM_BUFFER_BYTES {
            return;
        }
        stream.raw_json.push_str(partial_json);
        if stream.is_due()
            && let Some(capability) = capability
            && let Some(fields) = read_unfinished_object(&stream.raw_json)
        {
            stream.show(tool_call_id, &fields, capability);
        }
    }

    pub fn finish_tool(&mut self, tool_call_id: &str, capability: Option<&dyn ArtifactCapability>) {
        if let Some(mut stream) = self.active.remove(tool_call_id)
            && let Some(capability) = capability
            && let Some(fields) = read_unfinished_object(&stream.raw_json)
        {
            stream.show(tool_call_id, &fields, capability);
        }
    }

    pub fn observe_raw_input(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        raw_input: &Value,
        capability: &dyn ArtifactCapability,
    ) {
        if canonical_artifact_tool_name(tool_name).is_none()
            || !(self.active.contains_key(tool_call_id) || self.start_tool(tool_call_id, tool_name))
        {
            return;
        }
        let fields = match raw_input {
            Value::Object(fields) => Some(Cow::Borrowed(fields)),
            Value::String(raw) => read_unfinished_object(raw).map(Cow::Owned),
            _ => None,
        };
        if let Some(fields) = fields
            && let Some(stream) = self.active.get_mut(tool_call_id)
            && stream.is_due()
        {
            stream.show(tool_call_id, &fields, capability);
        }
    }

    pub fn clear(&mut self) {
        self.active.clear();
    }
}

impl ActiveStream {
    fn is_due(&self) -> bool {
        self.last_shown
            .is_none_or(|(at, _)| at.elapsed() >= STREAM_THROTTLE)
    }

    fn show(
        &mut self,
        tool_call_id: &str,
        fields: &Map<String, Value>,
        capability: &dyn ArtifactCapability,
    ) {
        let text = |name: &str| fields.get(name).and_then(Value::as_str);
        let named = |name: &str| text(name).map(str::trim).filter(|value| !value.is_empty());
        let artifact_id = ["artifact_id", "id", "artifactId"]
            .into_iter()
            .find_map(named);
        let is_patch = self.tool_name == "sage_patch_artifact";
        let content = if is_patch {
            let mut edits: Vec<(&str, &str)> = fields
                .get("edits")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    Some((item.get("find")?.as_str()?, item.get("replace")?.as_str()?))
                })
                .collect();
            if let (Some(find), Some(replace)) = (text("find"), text("replace")) {
                edits.push((find, replace));
            }
            artifact_id
                .and_then(|id| capability.patched_content(id, &edits, text("append")))
                .map(Cow::Owned)
        } else {
            text("content").map(Cow::Borrowed)
        };
        let content = content.unwrap_or_default();
        let has_title_of_new = self.tool_name == "sage_create_artifact" && named("title").is_some();
        if (content.is_empty() && !has_title_of_new)
            || self.last_shown.is_some_and(|(_, len)| len == content.len())
        {
            return;
        }
        self.last_shown = Some((Instant::now(), content.len()));
        capability.show_unsaved(UnsavedArtifact {
            tool_call_id: tool_call_id.to_owned(),
            artifact_id: artifact_id.map(str::to_owned),
            title: named("title").map(str::to_owned),
            kind: text("kind").and_then(|kind| ArtifactKind::parse(kind).ok()),
            language: named("language").map(str::to_owned),
            content: clip_utf8(&content, MAX_CONTENT_BYTES).to_owned(),
            open: fields.get("open").and_then(Value::as_bool).unwrap_or(true),
            is_patch,
        });
    }
}
