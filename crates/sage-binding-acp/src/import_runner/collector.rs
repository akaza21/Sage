//! Streaming `session/update` turn/item collector for `agy acp` `session/load` replay.

use sage_acp_core::{MessageFields, NoResources, bounded_redacted_safe_text};
use sage_acp_protocol::{
    contract::SafeText,
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::text::clip_utf8;
use serde_json::{Map, Value};

use super::{
    AntigravityDiscoveredSession, AntigravityLoadedItem, AntigravityLoadedSession,
    AntigravityLoadedTurn,
};
use crate::{StandardAcpEvent, StandardAcpProfile, StandardAcpTranslator};

const MAX_TURNS: usize = 200;
const MAX_ITEMS_PER_TURN: usize = 64;
const MAX_TEXT_BYTES: usize = 192 * 1024;
const TRUNCATED_SUFFIX: &str = "\n… [truncated on import]";

pub(super) struct LoadCollector<'a> {
    profile: &'static StandardAcpProfile,
    target: &'a AntigravityDiscoveredSession,
    title: Option<String>,
    turns: Vec<AntigravityLoadedTurn>,
    items: Vec<(Option<String>, AntigravityLoadedItem)>,
    native_id: Option<String>,
    has_cursor: bool,
    open: Option<(&'static str, String)>,
    translator: Option<StandardAcpTranslator>,
    truncated: bool,
}

impl<'a> LoadCollector<'a> {
    pub(super) fn new(
        profile: &'static StandardAcpProfile,
        target: &'a AntigravityDiscoveredSession,
    ) -> Self {
        let translator = StandardAcpTranslator::new(profile, &target.external_session_id).ok();
        Self {
            profile,
            target,
            title: target.title.clone(),
            turns: Vec::new(),
            items: Vec::new(),
            native_id: None,
            has_cursor: false,
            open: None,
            translator,
            truncated: false,
        }
    }

    fn flush_open(&mut self) {
        let Some((kind, raw)) = self.open.take() else {
            return;
        };
        if raw.is_empty() {
            return;
        }
        let (text, clip) = safe_text(kind, &raw);
        self.truncated |= clip;
        let (db_kind, payload) = match kind {
            "userPrompt" => ("text", NormalizedPayload::UserPrompt { text }),
            "thoughtSummary" => (
                "thoughtSummary",
                NormalizedPayload::ThoughtSummary {
                    summary: text,
                    duration_ms: None,
                    estimated_tokens: None,
                },
            ),
            _ => ("text", NormalizedPayload::Text { text, phase: None }),
        };
        self.items.push((
            None,
            AntigravityLoadedItem {
                kind: db_kind.into(),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload,
            },
        ));
    }

    fn commit_turn(&mut self) {
        self.flush_open();
        let mut items: Vec<_> = std::mem::take(&mut self.items)
            .into_iter()
            .map(|(_, i)| i)
            .collect();
        let native_turn_id = self.native_id.take();
        self.has_cursor = false;
        self.translator =
            StandardAcpTranslator::new(self.profile, &self.target.external_session_id).ok();
        if items.is_empty() {
            return;
        }
        if items.len() > MAX_ITEMS_PER_TURN {
            let first = items.remove(0);
            items.drain(..items.len().saturating_sub(MAX_ITEMS_PER_TURN - 1));
            items.insert(0, first);
            self.truncated = true;
        }
        let ts = self.target.updated_at_ms;
        self.turns.push(AntigravityLoadedTurn {
            native_turn_id,
            started_at_ms: ts,
            ended_at_ms: ts,
            items,
        });
    }

    fn append_chunk(&mut self, kind: &'static str, chunk: &str) {
        if self.open.as_ref().is_some_and(|(k, _)| *k != kind) {
            self.flush_open();
        }
        match &mut self.open {
            Some((_, buf)) => buf.push_str(chunk),
            slot => *slot = Some((kind, chunk.to_owned())),
        }
    }

    pub(super) fn ingest(&mut self, frame: Value) {
        let Some(params) = (frame.text("method") == Some("session/update"))
            .then(|| frame.object("params"))
            .flatten()
        else {
            return;
        };
        if params.text("sessionId") != Some(self.target.external_session_id.as_str()) {
            return;
        }
        let Some(update) = params.object("update") else {
            return;
        };
        match update.text("sessionUpdate") {
            Some("user_message_chunk") => {
                let chunk = extract_chunk_text(update);
                if chunk.is_empty() {
                    return;
                }
                if self.open.as_ref().is_none_or(|(k, _)| *k != "userPrompt")
                    && (!self.items.is_empty() || self.open.is_some())
                {
                    self.commit_turn();
                }
                self.append_chunk("userPrompt", &chunk);
            }
            Some(kind @ ("agent_thought_chunk" | "agent_message_chunk")) => {
                if !self.has_cursor {
                    let mid = update
                        .text("messageId")
                        .or_else(|| update.object("_meta").and_then(|m| m.text("messageId")));
                    if let Some(m) = mid.filter(|s| valid_id(s, 512)) {
                        self.native_id = Some(m.to_owned());
                    }
                }
                let field = if kind == "agent_thought_chunk" {
                    "thoughtSummary"
                } else {
                    "text"
                };
                self.append_chunk(field, &extract_chunk_text(update));
            }
            Some("cursor_update") => {
                let has_fork = update
                    .object("capabilities")
                    .and_then(|c| c.get("fork"))
                    .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
                if has_fork && let Some(cid) = update.text("cursorId").filter(|s| valid_id(s, 500))
                {
                    self.native_id = Some(format!("cursor:{cid}"));
                    self.has_cursor = true;
                }
            }
            Some("tool_call" | "tool_call_update" | "plan") => {
                self.flush_open();
                let Some(tr) = self.translator.as_mut() else {
                    return;
                };
                for ev in tr
                    .translate_notification_value(frame, &NoResources)
                    .into_iter()
                    .flatten()
                {
                    if let StandardAcpEvent::Item {
                        external_key,
                        lifecycle,
                        tool_state,
                        payload,
                    } = ev
                    {
                        let lc = if lifecycle.is_terminal() {
                            lifecycle
                        } else {
                            ItemLifecycle::Completed
                        };
                        let ts = matches!(payload, NormalizedPayload::ToolCall { .. }).then(|| {
                            tool_state
                                .filter(|t| t.is_terminal())
                                .unwrap_or(ToolState::Completed)
                        });
                        let key = external_key.as_str().to_owned();
                        let item = AntigravityLoadedItem {
                            kind: payload.kind().as_str().to_owned(),
                            lifecycle: lc,
                            tool_state: ts,
                            payload,
                        };
                        if let Some((_, ex)) = self
                            .items
                            .iter_mut()
                            .find(|(k, _)| k.as_deref() == Some(&key))
                        {
                            *ex = item;
                        } else {
                            self.items.push((Some(key), item));
                        }
                    }
                }
            }
            Some("session_info_update") => {
                if let Some(t) = update
                    .text("title")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.title = Some(t.to_owned());
                }
            }
            _ => {}
        }
    }

    pub(super) fn finish(mut self, model_id: Option<String>) -> AntigravityLoadedSession {
        self.commit_turn();
        if self.turns.len() > MAX_TURNS {
            self.turns.drain(..self.turns.len() - MAX_TURNS);
            self.truncated = true;
        }
        let ts = self.target.updated_at_ms;
        AntigravityLoadedSession {
            external_session_id: self.target.external_session_id.clone(),
            title: self.title,
            cwd: self.target.cwd.clone(),
            model_id,
            created_at_ms: ts,
            updated_at_ms: ts,
            truncated: self.truncated,
            turns: self.turns,
        }
    }
}

fn valid_id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn extract_chunk_text(update: &Map<String, Value>) -> String {
    if let Some(t) = update.object("content").and_then(|c| c.text("text")) {
        return t.to_owned();
    }
    if let Some(t) = update.text("text") {
        return t.to_owned();
    }
    update
        .list("content")
        .map(|a| a.iter().filter_map(|v| v.text("text")).collect())
        .unwrap_or_default()
}

fn safe_text(field: &'static str, raw: &str) -> (SafeText<262144>, bool) {
    let (cand, clip) = if raw.len() > MAX_TEXT_BYTES {
        (
            format!(
                "{}{TRUNCATED_SUFFIX}",
                clip_utf8(raw, MAX_TEXT_BYTES.saturating_sub(TRUNCATED_SUFFIX.len()))
            ),
            true,
        )
    } else {
        (raw.to_owned(), false)
    };
    let text = bounded_redacted_safe_text::<262144>(field, &cand)
        .unwrap_or_else(|_| SafeText::new(field, "").expect("empty"));
    (text, clip)
}

pub(super) fn parse_ts_ms(val: &Value) -> Option<i64> {
    val.as_i64()
        .map(|i| {
            if i < 10_000_000_000 {
                i.saturating_mul(1_000)
            } else {
                i
            }
        })
        .or_else(|| {
            val.as_str()
                .and_then(crate::runtime::parse_rfc3339_seconds)
                .map(|s| s.saturating_mul(1_000))
        })
}
