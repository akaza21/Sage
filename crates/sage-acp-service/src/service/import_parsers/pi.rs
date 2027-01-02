//! Bounded offline streaming parser for Pi sessions (`$PI_CODING_AGENT_DIR` /
//! `~/.pi/agent/sessions/<encoded-cwd>/*.jsonl`) with active `parentId` tree walk.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use serde_json::Value;

use super::{
    DiscoveredExternalSession, ImportParserError, MAX_ENTRIES_PER_SESSION_FILE,
    MAX_FILES_PER_HARNESS_SCAN, ParsedImportedSession, TurnAccumulator, extract_text_content,
    file_mtime_and_size, home_dir, non_empty_str, parse_timestamp_ms, read_bounded_jsonl,
    read_bounded_prefix_lines,
};

pub const PI_HARNESS_ID: &str = "pi";
pub const PI_BINDING_ID: &str = "pi-rpc";

pub fn resolve_pi_root(config_dir_override: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = config_dir_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("PI_CODING_AGENT_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(home_dir()?.join(".pi").join("agent"))
}

pub fn is_pi_session_key(key: &str) -> bool {
    (1..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn discover_pi_sessions(root: &Path, cancel: &AtomicBool) -> Vec<DiscoveredExternalSession> {
    let Ok(dir_entries) = fs::read_dir(root.join("sessions")) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for cwd_entry in dir_entries.flatten() {
        if cancel.load(Ordering::Acquire) || sessions.len() >= MAX_FILES_PER_HARNESS_SCAN {
            break;
        }
        let cwd_dir = cwd_entry.path();
        if !cwd_dir.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&cwd_dir) else {
            continue;
        };
        for file_entry in files.flatten() {
            if cancel.load(Ordering::Acquire) || sessions.len() >= MAX_FILES_PER_HARNESS_SCAN {
                break;
            }
            let path = file_entry.path();
            let Some(stem) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".jsonl"))
            else {
                continue;
            };
            if !is_pi_session_key(stem) {
                continue;
            }
            let Some((mtime_ms, size_bytes)) = file_mtime_and_size(&path) else {
                continue;
            };
            let (source_cwd, title_hint) = peek_pi_metadata(&path);
            sessions.push(DiscoveredExternalSession {
                harness_id: PI_HARNESS_ID.to_owned(),
                binding_id: PI_BINDING_ID.to_owned(),
                external_session_id: stem.to_owned(),
                source_path: Some(path),
                source_cwd,
                title_hint,
                mtime_ms,
                size_bytes,
            });
        }
    }
    sessions.sort_by_key(|b| std::cmp::Reverse(b.mtime_ms));
    sessions
}

fn peek_pi_metadata(path: &Path) -> (Option<String>, Option<String>) {
    let (mut cwd, mut title) = (None, None);
    read_bounded_prefix_lines(path, 32, 128 * 1024, |line| {
        let Ok(val) = serde_json::from_slice::<Value>(line) else {
            return true;
        };
        match val.get("type").and_then(Value::as_str) {
            Some("session") => {
                cwd = cwd
                    .take()
                    .or_else(|| non_empty_str(&val, "cwd").map(str::to_owned))
            }
            Some("session_info") => {
                if let Some(n) = non_empty_str(&val, "name") {
                    title = Some(n.to_owned());
                }
            }
            _ => {}
        }
        !(cwd.is_some() && title.is_some())
    });
    (cwd, title)
}

enum PiKind {
    SessionInfo(Option<String>),
    ModelChange(Option<String>),
    User(String),
    Assistant(Option<String>, Vec<PiBlock>),
    ToolResult {
        tool_call_id: String,
        output: String,
        is_error: bool,
    },
    Other,
}

enum PiBlock {
    Thinking(String),
    Text(String),
    ToolCall {
        id: String,
        name: String,
        input: Option<String>,
    },
}

struct PiNode {
    id: String,
    parent_id: Option<String>,
    timestamp_ms: i64,
    kind: PiKind,
}

pub fn parse_pi_session(
    path: &Path,
    external_session_id: &str,
) -> Result<ParsedImportedSession, ImportParserError> {
    let (mut nodes, mut order) = (HashMap::new(), Vec::new());
    let (mut explicit_leaf, mut source_cwd, mut harness_version) = (None, None, None);
    let mut header_ts = 0_i64;
    let (fallback_mtime, _) = file_mtime_and_size(path).unwrap_or((0, 0));

    read_bounded_jsonl(path, |line| {
        let Ok(val) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let entry_type = val.get("type").and_then(Value::as_str);
        if entry_type == Some("session") {
            source_cwd = non_empty_str(&val, "cwd")
                .map(str::to_owned)
                .or(source_cwd.take());
            harness_version = val
                .get("version")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
                .or(harness_version.take());
            header_ts = val
                .get("timestamp")
                .and_then(parse_timestamp_ms)
                .unwrap_or(header_ts);
            return;
        }
        if entry_type == Some("leaf") {
            explicit_leaf = non_empty_str(&val, "leafId")
                .or_else(|| non_empty_str(&val, "targetId"))
                .or_else(|| non_empty_str(&val, "id"))
                .map(str::to_owned)
                .or(explicit_leaf.take());
            return;
        }
        let id = non_empty_str(&val, "id")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("row-{}", order.len()));
        let parent_id = non_empty_str(&val, "parentId").map(str::to_owned);
        let timestamp_ms = val
            .get("timestamp")
            .and_then(parse_timestamp_ms)
            .unwrap_or(0);
        let kind = parse_pi_kind(entry_type, &val);
        order.push(id.clone());
        nodes.insert(
            id.clone(),
            PiNode {
                id,
                parent_id,
                timestamp_ms,
                kind,
            },
        );
    })?;

    let leaf = explicit_leaf
        .filter(|id| nodes.contains_key(id))
        .or_else(|| order.last().cloned());
    let mut acc = TurnAccumulator::default();
    acc.touch_ts(header_ts);
    let (mut title, mut model_id) = (None, None);

    for node in walk_pi_branch(&nodes, leaf.as_deref()) {
        let ts = acc.touch_ts(node.timestamp_ms);
        match &node.kind {
            PiKind::SessionInfo(Some(name)) => title = Some(name.clone()),
            PiKind::ModelChange(Some(m)) => model_id = Some(m.clone()),
            PiKind::User(text) if !text.trim().is_empty() => {
                acc.push_user(text, Some(node.id.clone()), ts)
            }
            PiKind::Assistant(model, blocks) => {
                if let Some(m) = model.as_ref() {
                    model_id = Some(m.clone());
                }
                for block in blocks {
                    match block {
                        PiBlock::Thinking(s) => acc.push_thought(s, ts),
                        PiBlock::Text(s) => acc.push_assistant_text(s, ts),
                        PiBlock::ToolCall { id, name, input } => {
                            acc.push_tool_call(Some(id), name, input.as_deref(), ts)
                        }
                    }
                }
            }
            PiKind::ToolResult {
                tool_call_id,
                output,
                is_error,
            } => {
                acc.fold_tool_output(tool_call_id, output, *is_error, ts);
            }
            _ => {}
        }
    }

    Ok(acc.into_session(
        external_session_id.to_owned(),
        title,
        source_cwd,
        model_id,
        harness_version,
        fallback_mtime,
    ))
}

fn walk_pi_branch<'a>(nodes: &'a HashMap<String, PiNode>, leaf: Option<&str>) -> Vec<&'a PiNode> {
    let (mut chain, mut visited) = (Vec::new(), HashSet::new());
    let mut cursor = leaf.map(str::to_owned);
    while let Some(id) = cursor {
        if chain.len() >= MAX_ENTRIES_PER_SESSION_FILE || !visited.insert(id.clone()) {
            break;
        }
        let Some(node) = nodes.get(&id) else { break };
        chain.push(node);
        cursor = node.parent_id.clone();
    }
    chain.reverse();
    chain
}

fn parse_pi_kind(entry_type: Option<&str>, val: &Value) -> PiKind {
    match entry_type {
        Some("session_info") => PiKind::SessionInfo(non_empty_str(val, "name").map(str::to_owned)),
        Some("model_change") => PiKind::ModelChange(format_pi_model(
            non_empty_str(val, "provider"),
            non_empty_str(val, "modelId").or_else(|| non_empty_str(val, "model")),
        )),
        Some("message") => {
            let Some(msg) = val.get("message") else {
                return PiKind::Other;
            };
            match msg.get("role").and_then(Value::as_str) {
                Some("user") => PiKind::User(extract_text_content(msg.get("content"), false)),
                Some("assistant") => PiKind::Assistant(
                    format_pi_model(non_empty_str(msg, "provider"), non_empty_str(msg, "model")),
                    parse_pi_blocks(msg.get("content")),
                ),
                Some("toolResult") => PiKind::ToolResult {
                    tool_call_id: non_empty_str(msg, "toolCallId")
                        .or_else(|| non_empty_str(val, "toolCallId"))
                        .unwrap_or_default()
                        .to_owned(),
                    output: extract_text_content(msg.get("content"), false),
                    is_error: msg.get("isError").and_then(Value::as_bool) == Some(true),
                },
                _ => PiKind::Other,
            }
        }
        _ => PiKind::Other,
    }
}

fn format_pi_model(provider: Option<&str>, model: Option<&str>) -> Option<String> {
    let model = model?;
    match provider {
        Some(p) if !model.starts_with(&format!("{p}/")) => Some(format!("{p}/{model}")),
        _ => Some(model.to_owned()),
    }
}

fn parse_pi_blocks(content: Option<&Value>) -> Vec<PiBlock> {
    let Some(val) = content else {
        return Vec::new();
    };
    if let Some(s) = val.as_str() {
        return (!s.trim().is_empty())
            .then(|| PiBlock::Text(s.to_owned()))
            .into_iter()
            .collect();
    }
    let mut blocks = Vec::new();
    for block in val.as_array().into_iter().flatten() {
        match block.get("type").and_then(Value::as_str) {
            Some("thinking") => {
                if let Some(t) =
                    non_empty_str(block, "thinking").or_else(|| non_empty_str(block, "text"))
                {
                    blocks.push(PiBlock::Thinking(t.to_owned()));
                }
            }
            Some("text") => {
                if let Some(t) = non_empty_str(block, "text") {
                    blocks.push(PiBlock::Text(t.to_owned()));
                }
            }
            Some("toolCall") => {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Tool")
                    .to_owned();
                let input = block
                    .get("arguments")
                    .or_else(|| block.get("input"))
                    .and_then(sage_acp_core::compact_json);
                blocks.push(PiBlock::ToolCall { id, name, input });
            }
            _ => {}
        }
    }
    blocks
}
