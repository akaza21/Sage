//! Bounded offline streaming session parsers for Claude Code, Codex, and Pi,
//! plus pure-Rust Git worktree-to-main-checkout path folding.

pub mod claude;
pub mod codex;
pub mod pi;
pub mod worktree;

use std::{collections::HashMap, path::PathBuf};

use sage_acp_core::{
    MAX_CHAT_TITLE_BYTES, bounded_redacted_output, bounded_redacted_safe_text, neutralized,
    normalized_label_text, redact_reply,
};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{NormalizedPayload, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::text::clip_utf8;
use serde_json::Value;
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) use worktree::{
    file_mtime_and_size, home_dir, read_bounded_jsonl, read_bounded_prefix_lines,
};

pub const MAX_FILES_PER_HARNESS_SCAN: usize = 5_000;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_TURNS_PER_IMPORTED_SESSION: usize = 200;
pub const MAX_ITEMS_PER_IMPORTED_TURN: usize = 64;
pub const MAX_TEXT_ITEM_BYTES: usize = 192 * 1024;
pub const MAX_ENTRIES_PER_SESSION_FILE: usize = 200_000;
const TRUNCATED_SUFFIX: &str = "\n… [truncated on import]";

#[derive(Debug, Error)]
pub enum ImportParserError {
    #[error("failed reading external session file: {0}")]
    Io(#[from] std::io::Error),
    #[error("external session file exceeded size bound")]
    Oversized,
    #[error("unsupported external session format: {0}")]
    Unsupported(String),
    #[error("malformed external session record: {0}")]
    Malformed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExternalSession {
    pub harness_id: String,
    pub binding_id: String,
    pub external_session_id: String,
    pub source_path: Option<PathBuf>,
    pub source_cwd: Option<String>,
    pub title_hint: Option<String>,
    pub mtime_ms: i64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImportedItem {
    pub kind: String,
    pub lifecycle: ItemLifecycle,
    pub tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImportedTurn {
    pub native_turn_id: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub items: Vec<ParsedImportedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImportedSession {
    pub external_session_id: String,
    pub title: Option<String>,
    pub source_cwd: Option<String>,
    pub model_id: Option<String>,
    pub harness_version: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub truncated: bool,
    pub turns: Vec<ParsedImportedTurn>,
}

pub(crate) fn non_empty_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn non_empty_owned(val: &Value, key: &str) -> Option<String> {
    non_empty_str(val, key).map(str::to_owned)
}

pub(crate) fn extract_text_content(content: Option<&Value>, allow_untyped: bool) -> String {
    let Some(val) = content else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_owned();
    }
    let Some(arr) = val.as_array() else {
        return String::new();
    };
    arr.iter()
        .filter_map(|item| {
            let kind = item.get("type").and_then(Value::as_str);
            let ok = allow_untyped
                || kind.is_none()
                || matches!(
                    kind,
                    Some("text" | "input_text" | "output_text" | "summary_text")
                );
            ok.then(|| item.get("text").and_then(Value::as_str))
                .flatten()
        })
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn parse_timestamp_ms(value: &Value) -> Option<i64> {
    if let Some(i) = value.as_i64() {
        return Some(if i < 10_000_000_000 {
            i.saturating_mul(1_000)
        } else {
            i
        });
    }
    if let Some(f) = value.as_f64().filter(|f| f.is_finite() && *f > 0.0) {
        return Some(if (f as i64) < 10_000_000_000 {
            (f * 1_000.0) as i64
        } else {
            f as i64
        });
    }
    let text = value.as_str()?.trim();
    let parsed = OffsetDateTime::parse(text, &Rfc3339).ok()?;
    i64::try_from(parsed.unix_timestamp_nanos() / 1_000_000).ok()
}

pub(crate) fn classify_imported_tool(name: &str) -> ToolCategory {
    let lower = name.trim().to_ascii_lowercase();
    if lower.starts_with("mcp__") || lower.starts_with("mcp:") {
        return ToolCategory::Mcp;
    }
    match lower.as_str() {
        "read" | "read_file" | "view_file" | "cat" | "view_file_outline" => ToolCategory::Read,
        "edit" | "multiedit" | "edit_file" | "apply_patch" | "patch" | "replace_file_content" => {
            ToolCategory::Edit
        }
        "write" | "write_file" | "write_to_file" | "create_file" => ToolCategory::Create,
        "delete_file" | "rm" => ToolCategory::Delete,
        "move_file" | "mv" => ToolCategory::Move,
        "ls" | "list" | "list_dir" => ToolCategory::List,
        "grep" | "glob" | "find" | "grep_search" | "find_by_name" | "search_code" => {
            ToolCategory::Search
        }
        "bash" | "shell" | "shell_command" | "exec_command" | "local_shell" | "run_command"
        | "powershell" | "terminal" => ToolCategory::Execute,
        "webfetch" | "fetch_url" | "read_url_content" => ToolCategory::Fetch,
        "websearch" | "web_search" | "search_web" => ToolCategory::WebSearch,
        "task" | "agent" | "invoke_subagent" => ToolCategory::Subagent,
        _ => ToolCategory::Other,
    }
}

pub(crate) fn safe_prose_text<const MAX: usize>(
    field: &'static str,
    raw: &str,
    cap: usize,
) -> (SafeText<MAX>, bool) {
    let effective = cap.min(MAX);
    let clean = neutralized(raw, false);
    let (candidate, clipped) = if clean.len() > effective {
        let head = clip_utf8(&clean, effective.saturating_sub(TRUNCATED_SUFFIX.len()));
        (format!("{head}{TRUNCATED_SUFFIX}"), true)
    } else {
        (clean.into_owned(), false)
    };
    let text = redact_reply(field, &candidate, effective)
        .ok()
        .and_then(|s| SafeText::new(field, s).ok())
        .unwrap_or_else(|| {
            SafeText::new(field, bounded_redacted_output(&candidate, effective))
                .expect("bounded text")
        });
    (text, clipped)
}

#[derive(Default)]
pub(crate) struct TurnAccumulator {
    pub(crate) turns: Vec<ParsedImportedTurn>,
    tool_index: HashMap<String, (usize, usize)>,
    pub(crate) created_at_ms: i64,
    pub(crate) updated_at_ms: i64,
    pub(crate) truncated: bool,
}

impl TurnAccumulator {
    pub(crate) fn touch_ts(&mut self, ts: i64) -> i64 {
        let eff = if ts > 0 { ts } else { self.updated_at_ms };
        if eff > 0 {
            if self.created_at_ms == 0 || eff < self.created_at_ms {
                self.created_at_ms = eff;
            }
            self.updated_at_ms = self.updated_at_ms.max(eff);
        }
        eff
    }

    pub(crate) fn ensure_turn(&mut self, ts: i64, native_turn_id: Option<String>) -> usize {
        if self.turns.is_empty() {
            self.turns.push(ParsedImportedTurn {
                native_turn_id,
                started_at_ms: ts,
                ended_at_ms: ts,
                items: Vec::new(),
            });
        }
        let idx = self.turns.len() - 1;
        if ts > 0 {
            self.turns[idx].ended_at_ms = self.turns[idx].ended_at_ms.max(ts);
        }
        idx
    }

    pub(crate) fn push_user(&mut self, raw: &str, native_turn_id: Option<String>, ts: i64) {
        let (text, clipped) = safe_prose_text::<262144>("userPrompt", raw, MAX_TEXT_ITEM_BYTES);
        self.truncated |= clipped;
        let item = ParsedImportedItem {
            kind: "text".into(),
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: NormalizedPayload::UserPrompt { text },
        };
        self.turns.push(ParsedImportedTurn {
            native_turn_id,
            started_at_ms: ts,
            ended_at_ms: ts,
            items: vec![item],
        });
    }

    pub(crate) fn push_assistant_text(&mut self, raw: &str, ts: i64) {
        let idx = self.ensure_turn(ts, None);
        let (text, clipped) = safe_prose_text::<262144>("text", raw, MAX_TEXT_ITEM_BYTES);
        self.truncated |= clipped;
        self.turns[idx].items.push(ParsedImportedItem {
            kind: "text".into(),
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: NormalizedPayload::Text { text, phase: None },
        });
    }

    pub(crate) fn push_thought(&mut self, raw: &str, ts: i64) {
        let idx = self.ensure_turn(ts, None);
        let (summary, clipped) =
            safe_prose_text::<262144>("thoughtSummary", raw, MAX_TEXT_ITEM_BYTES);
        self.truncated |= clipped;
        self.turns[idx].items.push(ParsedImportedItem {
            kind: "thoughtSummary".into(),
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: NormalizedPayload::ThoughtSummary {
                summary,
                duration_ms: None,
                estimated_tokens: None,
            },
        });
    }

    pub(crate) fn push_tool_call(
        &mut self,
        call_id: Option<&str>,
        name: &str,
        input: Option<&str>,
        ts: i64,
    ) {
        let idx = self.ensure_turn(ts, None);
        let label = normalized_label_text::<512>("toolLabel", name)
            .unwrap_or_else(|_| SafeText::new("toolLabel", "Tool").expect("fixed label"));
        let input_summary = input
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| bounded_redacted_safe_text::<65536>("toolInput", s).ok());
        let item_idx = self.turns[idx].items.len();
        self.turns[idx].items.push(ParsedImportedItem {
            kind: "toolCall".into(),
            lifecycle: ItemLifecycle::Completed,
            tool_state: Some(ToolState::Completed),
            payload: NormalizedPayload::ToolCall {
                category: classify_imported_tool(name),
                label,
                input_summary,
                output_summary: None,
                locations: BoundedVec::default(),
                command_activity: Default::default(),
                execution: ToolExecution::default(),
            },
        });
        if let Some(cid) = call_id.filter(|s| !s.is_empty()) {
            self.tool_index.insert(cid.to_owned(), (idx, item_idx));
        }
    }

    pub(crate) fn fold_tool_output(&mut self, call_id: &str, output: &str, failed: bool, ts: i64) {
        let Some(&(t_idx, i_idx)) = self.tool_index.get(call_id) else {
            return;
        };
        let Some(item) = self
            .turns
            .get_mut(t_idx)
            .and_then(|t| t.items.get_mut(i_idx))
        else {
            return;
        };
        let trimmed = output.trim();
        if let NormalizedPayload::ToolCall { output_summary, .. } = &mut item.payload
            && !trimmed.is_empty()
        {
            *output_summary = bounded_redacted_safe_text::<65536>("toolOutput", trimmed).ok();
        }
        if failed {
            item.lifecycle = ItemLifecycle::Failed;
            item.tool_state = Some(ToolState::Failed);
        }
        if ts > 0 {
            self.turns[t_idx].ended_at_ms = self.turns[t_idx].ended_at_ms.max(ts);
        }
    }

    pub(crate) fn into_session(
        mut self,
        external_session_id: String,
        title: Option<String>,
        source_cwd: Option<String>,
        model_id: Option<String>,
        harness_version: Option<String>,
        fallback_mtime: i64,
    ) -> ParsedImportedSession {
        self.turns.retain(|t| !t.items.is_empty());
        if self.turns.len() > MAX_TURNS_PER_IMPORTED_SESSION {
            let drop_n = self.turns.len() - MAX_TURNS_PER_IMPORTED_SESSION;
            self.turns.drain(..drop_n);
            self.truncated = true;
        }
        for turn in &mut self.turns {
            if turn.items.len() > MAX_ITEMS_PER_IMPORTED_TURN {
                let first = turn.items.remove(0);
                let drop_mid = turn
                    .items
                    .len()
                    .saturating_sub(MAX_ITEMS_PER_IMPORTED_TURN - 1);
                turn.items.drain(..drop_mid);
                turn.items.insert(0, first);
                self.truncated = true;
            }
        }
        let title = title.or_else(|| first_prompt_title(&self.turns));
        let created_at_ms = if self.created_at_ms > 0 {
            self.created_at_ms
        } else {
            fallback_mtime
        };
        let updated_at_ms = self.updated_at_ms.max(created_at_ms).max(fallback_mtime);
        ParsedImportedSession {
            external_session_id,
            title,
            source_cwd,
            model_id,
            harness_version,
            created_at_ms,
            updated_at_ms,
            truncated: self.truncated,
            turns: self.turns,
        }
    }
}

fn first_prompt_title(turns: &[ParsedImportedTurn]) -> Option<String> {
    turns.iter().flat_map(|t| &t.items).find_map(|item| {
        let NormalizedPayload::UserPrompt { text } = &item.payload else {
            return None;
        };
        let line = text
            .as_str()
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())?;
        let clipped = clip_utf8(line, MAX_CHAT_TITLE_BYTES).trim();
        (!clipped.is_empty()).then(|| clipped.to_owned())
    })
}
