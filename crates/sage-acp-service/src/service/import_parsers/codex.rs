//! Bounded offline streaming parser for Codex rollout JSONL sessions,
//! enriched read-only from `session_index.jsonl` and `state_5.sqlite`.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use serde_json::Value;

use super::{
    DiscoveredExternalSession, ImportParserError, MAX_FILES_PER_HARNESS_SCAN,
    ParsedImportedSession, TurnAccumulator, extract_text_content, file_mtime_and_size, home_dir,
    non_empty_owned, non_empty_str, parse_timestamp_ms, read_bounded_jsonl,
    read_bounded_prefix_lines,
};

pub const CODEX_HARNESS_ID: &str = "codex";
pub const CODEX_BINDING_ID: &str = "codex-app-server";
const MAX_SCAN_DEPTH: usize = 4;

#[derive(Debug, Clone, Default)]
pub struct CodexDiscoveryResult {
    pub sessions: Vec<DiscoveredExternalSession>,
    pub skipped_unsupported: u32,
}

#[derive(Default)]
struct CodexIndexEntry {
    title: Option<String>,
    cwd: Option<String>,
    updated_at_ms: i64,
}

struct CodexScan<'a> {
    cancel: &'a AtomicBool,
    index: HashMap<String, CodexIndexEntry>,
    by_id: HashMap<String, DiscoveredExternalSession>,
    skipped_unsupported: u32,
    scanned: usize,
}

pub fn resolve_codex_root(config_dir_override: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = config_dir_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(home_dir()?.join(".codex"))
}

pub fn discover_codex_sessions(root: &Path, cancel: &AtomicBool) -> CodexDiscoveryResult {
    let mut scan = CodexScan {
        cancel,
        index: load_codex_metadata_index(root),
        by_id: HashMap::new(),
        skipped_unsupported: 0,
        scanned: 0,
    };
    for subdir in ["sessions", "archived_sessions"] {
        let base = root.join(subdir);
        if base.is_dir() {
            scan.walk(&base, 0);
        }
    }
    if scan.skipped_unsupported > 0 {
        tracing::debug!(
            skipped_unsupported = scan.skipped_unsupported,
            "Codex scan skipped compressed .jsonl.zst rollouts"
        );
    }
    let mut sessions: Vec<DiscoveredExternalSession> = scan.by_id.into_values().collect();
    sessions.sort_by_key(|b| std::cmp::Reverse(b.mtime_ms));
    CodexDiscoveryResult {
        sessions,
        skipped_unsupported: scan.skipped_unsupported,
    }
}

fn load_codex_metadata_index(root: &Path) -> HashMap<String, CodexIndexEntry> {
    let mut map = HashMap::new();
    let sqlite = root.join("state_5.sqlite");
    if sqlite.is_file() {
        for r in sage_acp_store::read_codex_state_threads(&sqlite, MAX_FILES_PER_HARNESS_SCAN) {
            map.insert(
                r.thread_id,
                CodexIndexEntry {
                    title: r.title,
                    cwd: r.cwd,
                    updated_at_ms: r.updated_at_ms,
                },
            );
        }
    }
    let idx = root.join("session_index.jsonl");
    if idx.is_file() {
        let mut count = 0_usize;
        let _ = read_bounded_jsonl(&idx, |line| {
            let Ok(val) = serde_json::from_slice::<Value>(line) else {
                return;
            };
            let Some(id) = non_empty_str(&val, "id").filter(|s| s.len() <= 512) else {
                return;
            };
            if count >= MAX_FILES_PER_HARNESS_SCAN {
                return;
            }
            count += 1;
            let entry = map.entry(id.to_owned()).or_default();
            entry.title = non_empty_owned(&val, "thread_name")
                .or_else(|| non_empty_owned(&val, "title"))
                .or(entry.title.take());
            if let Some(ts) = val.get("updated_at").and_then(parse_timestamp_ms) {
                entry.updated_at_ms = entry.updated_at_ms.max(ts);
            }
        });
    }
    map
}

impl CodexScan<'_> {
    fn walk(&mut self, dir: &Path, depth: usize) {
        if depth > MAX_SCAN_DEPTH
            || self.cancel.load(Ordering::Acquire)
            || self.scanned >= MAX_FILES_PER_HARNESS_SCAN
        {
            return;
        }
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if self.cancel.load(Ordering::Acquire) || self.scanned >= MAX_FILES_PER_HARNESS_SCAN {
                break;
            }
            let path = entry.path();
            if path.is_dir() {
                self.walk(&path, depth + 1);
                continue;
            }
            let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| n.starts_with("rollout-"))
            else {
                continue;
            };
            if name.ends_with(".jsonl.zst") {
                self.skipped_unsupported = self.skipped_unsupported.saturating_add(1);
                continue;
            }
            if !name.ends_with(".jsonl") {
                continue;
            }
            let Some((mtime_ms, size_bytes)) = file_mtime_and_size(&path) else {
                continue;
            };
            self.scanned += 1;
            let (meta_id, meta_cwd, meta_ts) = peek_codex_meta(&path);
            let Some(sid) = meta_id.or_else(|| fallback_id_from_filename(name)) else {
                continue;
            };
            let meta = self.index.get(&sid);
            let cand = DiscoveredExternalSession {
                harness_id: CODEX_HARNESS_ID.to_owned(),
                binding_id: CODEX_BINDING_ID.to_owned(),
                external_session_id: sid.clone(),
                source_path: Some(path),
                source_cwd: meta_cwd.or_else(|| meta.and_then(|m| m.cwd.clone())),
                title_hint: meta.and_then(|m| m.title.clone()),
                mtime_ms: mtime_ms
                    .max(meta_ts)
                    .max(meta.map_or(0, |m| m.updated_at_ms)),
                size_bytes,
            };
            if self
                .by_id
                .get(&sid)
                .is_none_or(|e| cand.mtime_ms > e.mtime_ms)
            {
                self.by_id.insert(sid, cand);
            }
        }
    }
}

fn peek_codex_meta(path: &Path) -> (Option<String>, Option<String>, i64) {
    let (mut id, mut cwd, mut ts) = (None, None, 0_i64);
    read_bounded_prefix_lines(path, 8, 64 * 1024, |line| {
        let Ok(val) = serde_json::from_slice::<Value>(line) else {
            return true;
        };
        if val.get("type").and_then(Value::as_str) != Some("session_meta") {
            return true;
        }
        if let Some(p) = val.get("payload") {
            id = non_empty_owned(p, "id").filter(|s| s.len() <= 512);
            cwd = non_empty_owned(p, "cwd");
        }
        ts = val
            .get("timestamp")
            .or_else(|| val.pointer("/payload/timestamp"))
            .and_then(parse_timestamp_ms)
            .unwrap_or(0);
        false
    });
    (id, cwd, ts)
}

fn fallback_id_from_filename(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".jsonl")?;
    if stem.len() >= 36 && uuid::Uuid::parse_str(&stem[stem.len() - 36..]).is_ok() {
        return Some(stem[stem.len() - 36..].to_owned());
    }
    (!stem.is_empty() && stem.len() <= 512).then(|| stem.to_owned())
}

#[derive(Default)]
struct CodexParseState {
    acc: TurnAccumulator,
    external_session_id: Option<String>,
    source_cwd: Option<String>,
    model_id: Option<String>,
    harness_version: Option<String>,
    pending_turn_id: Option<String>,
    last_user: Option<String>,
    last_assistant: Option<String>,
    last_thought: Option<String>,
}

impl CodexParseState {
    fn push_user(&mut self, text: &str, turn_id: Option<String>, ts: i64) {
        let trimmed = text.trim();
        if trimmed.is_empty() || self.last_user.as_deref() == Some(trimmed) {
            if let Some(tid) = turn_id
                && let Some(last) = self.acc.turns.last_mut()
                && last.native_turn_id.is_none()
            {
                last.native_turn_id = Some(tid);
            }
            return;
        }
        let native = turn_id.or_else(|| self.pending_turn_id.take());
        self.acc.push_user(trimmed, native, ts);
        self.last_user = Some(trimmed.to_owned());
        self.last_assistant = None;
        self.last_thought = None;
    }

    fn push_dedup(&mut self, thought: bool, text: &str, ts: i64) {
        let trimmed = text.trim();
        let slot = if thought {
            &mut self.last_thought
        } else {
            &mut self.last_assistant
        };
        if trimmed.is_empty() || slot.as_deref() == Some(trimmed) {
            return;
        }
        *slot = Some(trimmed.to_owned());
        if thought {
            self.acc.push_thought(trimmed, ts);
        } else {
            self.acc.push_assistant_text(trimmed, ts);
        }
    }
}

pub fn parse_codex_session(
    path: &Path,
    title_override: Option<&str>,
    cwd_override: Option<&str>,
) -> Result<ParsedImportedSession, ImportParserError> {
    let file_name = path.file_name().and_then(|n| n.to_str());
    if file_name.is_some_and(|n| n.ends_with(".jsonl.zst")) {
        return Err(ImportParserError::Unsupported(
            "compressed Codex .jsonl.zst archive".into(),
        ));
    }
    let (fallback_mtime, _) = file_mtime_and_size(path).unwrap_or((0, 0));
    let mut state = CodexParseState::default();
    read_bounded_jsonl(path, |line| {
        let Ok(val) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let ts = state.acc.touch_ts(
            val.get("timestamp")
                .and_then(parse_timestamp_ms)
                .unwrap_or(0),
        );
        let top_tid = extract_turn_id(&val);
        let Some(p) = val.get("payload") else {
            return;
        };
        match val.get("type").and_then(Value::as_str) {
            Some("session_meta") => {
                state.external_session_id =
                    non_empty_owned(p, "id").or(state.external_session_id.take());
                state.source_cwd = non_empty_owned(p, "cwd").or(state.source_cwd.take());
                state.harness_version =
                    non_empty_owned(p, "cli_version").or(state.harness_version.take());
                state.model_id = non_empty_owned(p, "model").or(state.model_id.take());
            }
            Some("turn_context") => {
                state.model_id = non_empty_owned(p, "model").or(state.model_id.take());
                if state.source_cwd.is_none() {
                    state.source_cwd = non_empty_owned(p, "cwd");
                }
                state.pending_turn_id = extract_turn_id(p)
                    .or(top_tid)
                    .or(state.pending_turn_id.take());
            }
            Some("event_msg") => handle_event_msg(&mut state, p, top_tid, ts),
            Some("response_item") => handle_response_item(&mut state, p, top_tid, ts),
            _ => {}
        }
    })?;

    let external_id = state
        .external_session_id
        .or_else(|| file_name.and_then(fallback_id_from_filename))
        .ok_or_else(|| ImportParserError::Malformed("missing Codex session id".into()))?;
    let clean = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Ok(state.acc.into_session(
        external_id,
        clean(title_override),
        state.source_cwd.or_else(|| clean(cwd_override)),
        state.model_id,
        state.harness_version,
        fallback_mtime,
    ))
}

fn handle_event_msg(state: &mut CodexParseState, p: &Value, top_tid: Option<String>, ts: i64) {
    let tid = extract_turn_id(p).or(top_tid);
    match (
        p.get("type").and_then(Value::as_str),
        p.get("message")
            .or_else(|| p.get("text"))
            .and_then(Value::as_str),
    ) {
        (Some("task_started" | "turn_started"), _) => {
            state.pending_turn_id = tid.or(state.pending_turn_id.take());
        }
        (Some("user_message"), Some(m)) => state.push_user(m, tid, ts),
        (Some("agent_message"), Some(m)) => state.push_dedup(false, m, ts),
        (Some("agent_reasoning"), Some(t)) => state.push_dedup(true, t, ts),
        (Some("turn_aborted" | "task_complete"), _) => {
            if let Some(last) = state.acc.turns.last_mut() {
                last.ended_at_ms = last.ended_at_ms.max(ts);
            }
        }
        _ => {}
    }
}

fn handle_response_item(state: &mut CodexParseState, p: &Value, top_tid: Option<String>, ts: i64) {
    let tid = extract_turn_id(p).or(top_tid);
    let call_id = p.get("call_id").and_then(Value::as_str);
    match p.get("type").and_then(Value::as_str) {
        Some("message") => {
            let text = extract_text_content(p.get("content"), false);
            match p.get("role").and_then(Value::as_str) {
                Some("user") => state.push_user(&text, tid, ts),
                Some("assistant") => state.push_dedup(false, &text, ts),
                _ => {}
            }
        }
        Some("reasoning") => {
            let text = extract_text_content(p.get("summary").or_else(|| p.get("content")), false);
            state.push_dedup(true, &text, ts);
        }
        Some("function_call" | "custom_tool_call") => {
            let name = p.get("name").and_then(Value::as_str).unwrap_or("Tool");
            let input = p
                .get("arguments")
                .or_else(|| p.get("input"))
                .and_then(sage_acp_core::compact_json);
            state
                .acc
                .push_tool_call(call_id, name, input.as_deref(), ts);
        }
        Some("function_call_output" | "custom_tool_call_output") => {
            if let Some(cid) = call_id {
                let out = match p.get("output") {
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => v.to_string(),
                    None => String::new(),
                };
                let failed = p.get("is_error").and_then(Value::as_bool) == Some(true)
                    || p.get("status").and_then(Value::as_str) == Some("failed");
                state.acc.fold_tool_output(cid, &out, failed, ts);
            }
        }
        Some("local_shell_call") => {
            let cmd = p.pointer("/action/command").map(|v| match v {
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            });
            state
                .acc
                .push_tool_call(call_id, "shell", cmd.as_deref(), ts);
        }
        _ => {}
    }
}

fn extract_turn_id(val: &Value) -> Option<String> {
    non_empty_owned(val, "turn_id")
        .or_else(|| non_empty_owned(val, "turnId"))
        .filter(|s| s.len() <= 512)
}
