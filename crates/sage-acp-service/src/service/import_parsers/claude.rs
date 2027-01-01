//! Bounded offline streaming parser for Claude Code JSONL transcripts
//! (`$CLAUDE_CONFIG_DIR` / `~/.claude/projects/*/*.jsonl`).

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use serde_json::Value;
use uuid::Uuid;

use super::{
    DiscoveredExternalSession, ImportParserError, MAX_ENTRIES_PER_SESSION_FILE,
    MAX_FILES_PER_HARNESS_SCAN, ParsedImportedSession, TurnAccumulator, extract_text_content,
    file_mtime_and_size, home_dir, non_empty_str, parse_timestamp_ms, read_bounded_jsonl,
    read_bounded_prefix_lines,
};

pub const CLAUDE_HARNESS_ID: &str = "claude-code";
pub const CLAUDE_BINDING_ID: &str = "claude-code-sdk";

pub fn resolve_claude_root(config_dir_override: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = config_dir_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(home_dir()?.join(".claude"))
}

pub fn is_claude_uuid(value: &str) -> bool {
    Uuid::parse_str(value)
        .ok()
        .is_some_and(|parsed| parsed.hyphenated().to_string() == value)
}

pub fn discover_claude_sessions(
    root: &Path,
    cancel: &AtomicBool,
) -> Vec<DiscoveredExternalSession> {
    let Ok(project_entries) = fs::read_dir(root.join("projects")) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for project_entry in project_entries.flatten() {
        if cancel.load(Ordering::Acquire) || sessions.len() >= MAX_FILES_PER_HARNESS_SCAN {
            break;
        }
        let project_path = project_entry.path();
        if !project_path.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&project_path) else {
            continue;
        };
        for file_entry in files.flatten() {
            if cancel.load(Ordering::Acquire) || sessions.len() >= MAX_FILES_PER_HARNESS_SCAN {
                break;
            }
            let path = file_entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("agent-") {
                continue;
            }
            let Some(stem) = name.strip_suffix(".jsonl").filter(|s| is_claude_uuid(s)) else {
                continue;
            };
            let Some((mtime_ms, size_bytes)) = file_mtime_and_size(&path) else {
                continue;
            };
            let (source_cwd, title_hint) = peek_claude_metadata(&path);
            sessions.push(DiscoveredExternalSession {
                harness_id: CLAUDE_HARNESS_ID.to_owned(),
                binding_id: CLAUDE_BINDING_ID.to_owned(),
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

fn peek_claude_metadata(path: &Path) -> (Option<String>, Option<String>) {
    let (mut cwd, mut title) = (None, None);
    read_bounded_prefix_lines(path, 64, 256 * 1024, |line| {
        let Ok(val) = serde_json::from_slice::<Value>(line) else {
            return true;
        };
        cwd = cwd
            .take()
            .or_else(|| non_empty_str(&val, "cwd").map(str::to_owned));
        if let Some(found) = extract_claude_title(&val) {
            title = Some(found);
        }
        !(cwd.is_some() && title.is_some())
    });
    (cwd, title)
}

enum ClaudeContent {
    User {
        text: Option<String>,
        tool_results: Vec<(String, String, bool)>,
    },
    Assistant {
        model: Option<String>,
        blocks: Vec<ClaudeBlock>,
    },
    Other,
}

enum ClaudeBlock {
    Thinking(String),
    Text(String),
    ToolUse {
        id: String,
        name: String,
        input: Option<String>,
    },
}

struct ClaudeNode {
    uuid: String,
    parent_uuid: Option<String>,
    timestamp_ms: i64,
    content: ClaudeContent,
}

pub fn parse_claude_session(
    path: &Path,
    expected_session_id: &str,
) -> Result<ParsedImportedSession, ImportParserError> {
    let mut nodes: HashMap<String, ClaudeNode> = HashMap::new();
    let (mut leaf_uuid, mut source_cwd, mut harness_version, mut title) = (None, None, None, None);
    let (fallback_mtime, _) = file_mtime_and_size(path).unwrap_or((0, 0));

    read_bounded_jsonl(path, |line| {
        let Ok(val) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if let Some(found) = extract_claude_title(&val) {
            title = Some(found);
        }
        if val.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || val.get("isMeta").and_then(Value::as_bool) == Some(true)
        {
            return;
        }
        if let Some(sid) = non_empty_str(&val, "sessionId")
            && !expected_session_id.is_empty()
            && sid != expected_session_id
        {
            return;
        }
        source_cwd = source_cwd
            .take()
            .or_else(|| non_empty_str(&val, "cwd").map(str::to_owned));
        harness_version = harness_version
            .take()
            .or_else(|| non_empty_str(&val, "version").map(str::to_owned));
        let Some(uuid) = non_empty_str(&val, "uuid").map(str::to_owned) else {
            return;
        };
        let parent_uuid = non_empty_str(&val, "parentUuid").map(str::to_owned);
        let timestamp_ms = val
            .get("timestamp")
            .and_then(parse_timestamp_ms)
            .unwrap_or(0);
        let content = match val.get("type").and_then(Value::as_str) {
            Some("user") => parse_user_content(&val),
            Some("assistant") => parse_assistant_content(&val),
            _ => ClaudeContent::Other,
        };
        if !matches!(content, ClaudeContent::Other) {
            leaf_uuid = Some(uuid.clone());
        }
        nodes.insert(
            uuid.clone(),
            ClaudeNode {
                uuid,
                parent_uuid,
                timestamp_ms,
                content,
            },
        );
    })?;

    let mut acc = TurnAccumulator::default();
    let mut model_id: Option<String> = None;
    for node in walk_active_branch(&nodes, leaf_uuid.as_deref()) {
        let ts = acc.touch_ts(node.timestamp_ms);
        match &node.content {
            ClaudeContent::User { text, tool_results } => {
                for (tool_use_id, output, is_error) in tool_results {
                    acc.fold_tool_output(tool_use_id, output, *is_error, ts);
                }
                if let Some(prompt) = text.as_deref().filter(|s| !s.trim().is_empty()) {
                    acc.push_user(prompt, Some(node.uuid.clone()), ts);
                }
            }
            ClaudeContent::Assistant { model, blocks } => {
                if let Some(m) = model.as_ref() {
                    model_id = Some(m.clone());
                }
                for block in blocks {
                    match block {
                        ClaudeBlock::Thinking(s) => acc.push_thought(s, ts),
                        ClaudeBlock::Text(s) => acc.push_assistant_text(s, ts),
                        ClaudeBlock::ToolUse { id, name, input } => {
                            acc.push_tool_call(Some(id), name, input.as_deref(), ts);
                        }
                    }
                }
            }
            ClaudeContent::Other => {}
        }
    }

    Ok(acc.into_session(
        expected_session_id.to_owned(),
        title,
        source_cwd,
        model_id,
        harness_version,
        fallback_mtime,
    ))
}

fn walk_active_branch<'a>(
    nodes: &'a HashMap<String, ClaudeNode>,
    leaf: Option<&str>,
) -> Vec<&'a ClaudeNode> {
    let (mut chain, mut visited) = (Vec::new(), HashSet::new());
    let mut cursor = leaf.map(str::to_owned);
    while let Some(id) = cursor {
        if chain.len() >= MAX_ENTRIES_PER_SESSION_FILE || !visited.insert(id.clone()) {
            break;
        }
        let Some(node) = nodes.get(&id) else { break };
        chain.push(node);
        cursor = node.parent_uuid.clone();
    }
    chain.reverse();
    chain
}

fn extract_claude_title(val: &Value) -> Option<String> {
    match val.get("type").and_then(Value::as_str)? {
        "custom-title" => non_empty_str(val, "customTitle").or_else(|| non_empty_str(val, "title")),
        "summary" => non_empty_str(val, "summary"),
        _ => None,
    }
    .map(str::to_owned)
}

fn parse_user_content(val: &Value) -> ClaudeContent {
    let Some(content) = val.pointer("/message/content") else {
        return ClaudeContent::Other;
    };
    if let Some(s) = content.as_str() {
        return ClaudeContent::User {
            text: (!s.trim().is_empty()).then(|| s.to_owned()),
            tool_results: Vec::new(),
        };
    }
    let Some(arr) = content.as_array() else {
        return ClaudeContent::Other;
    };
    let (mut texts, mut tool_results) = (Vec::new(), Vec::new());
    for block in arr {
        match block.get("type").and_then(Value::as_str) {
            Some("tool_result") => {
                let id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
                let out = extract_text_content(block.get("content"), true);
                tool_results.push((id, out, is_error));
            }
            Some("text") => {
                if let Some(t) = non_empty_str(block, "text") {
                    texts.push(t);
                }
            }
            _ => {}
        }
    }
    ClaudeContent::User {
        text: (!texts.is_empty()).then(|| texts.join("\n")),
        tool_results,
    }
}

fn parse_assistant_content(val: &Value) -> ClaudeContent {
    let model = val
        .pointer("/message")
        .and_then(|m| non_empty_str(m, "model"))
        .map(str::to_owned);
    let Some(content) = val.pointer("/message/content") else {
        return ClaudeContent::Assistant {
            model,
            blocks: Vec::new(),
        };
    };
    if let Some(s) = content.as_str() {
        let blocks = (!s.trim().is_empty())
            .then(|| ClaudeBlock::Text(s.to_owned()))
            .into_iter()
            .collect();
        return ClaudeContent::Assistant { model, blocks };
    }
    let mut blocks = Vec::new();
    for block in content.as_array().into_iter().flatten() {
        match block.get("type").and_then(Value::as_str) {
            Some("thinking") => {
                if let Some(t) =
                    non_empty_str(block, "thinking").or_else(|| non_empty_str(block, "text"))
                {
                    blocks.push(ClaudeBlock::Thinking(t.to_owned()));
                }
            }
            Some("text") => {
                if let Some(t) = non_empty_str(block, "text") {
                    blocks.push(ClaudeBlock::Text(t.to_owned()));
                }
            }
            Some("tool_use") => {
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
                let input = block.get("input").and_then(sage_acp_core::compact_json);
                blocks.push(ClaudeBlock::ToolUse { id, name, input });
            }
            _ => {}
        }
    }
    ClaudeContent::Assistant { model, blocks }
}
