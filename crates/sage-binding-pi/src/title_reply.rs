use sage_acp_core::MessageFields;
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

const AGENT_SETTLED_GRACE: Duration = Duration::from_millis(150);
const MAX_STDOUT_BYTES: u64 = 512 * 1024;
const MAX_LINE_BYTES: u64 = 128 * 1024;
const MAX_TITLE_RAW_BYTES: usize = 1024;

pub async fn read_title(stdout: impl AsyncRead + Unpin) -> Option<String> {
    let mut output = BufReader::new(stdout.take(MAX_STDOUT_BYTES));
    let mut title = None;
    let mut streamed_text = String::new();
    let mut ended = false;
    while let Some(line) = next_line(&mut output, ended).await {
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let Some(kind) = value.text("type") else {
            continue;
        };
        match kind {
            "message_update" if value["assistantMessageEvent"]["type"] == "text_delta" => {
                if let Some(delta) = value["assistantMessageEvent"]["delta"].as_str() {
                    if streamed_text.len() + delta.len() > MAX_TITLE_RAW_BYTES {
                        return None;
                    }
                    streamed_text.push_str(delta);
                }
            }
            "response" if value.get("success") != Some(&Value::Bool(true)) => {
                tracing::info!(command = ?value.get("command"), "Isolated Pi title RPC rejected");
                return None;
            }
            "message_end" if value["message"]["role"] == "assistant" => {
                let message = &value["message"];
                let stop = message.text("stopReason");
                if !matches!(stop, Some("stop" | "end_turn")) {
                    tracing::info!(reason = ?stop, "Isolated Pi title assistant failed");
                    return None;
                }
                let blocks = message["content"].as_array().into_iter().flatten();
                let text: String = blocks
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect();
                if text.len() > MAX_TITLE_RAW_BYTES {
                    return None;
                }
                let candidate = if text.trim().is_empty() {
                    streamed_text.as_str()
                } else {
                    text.as_str()
                };
                title = parse_title_candidate(candidate);
                tracing::info!(
                    accepted = title.is_some(),
                    raw_len = candidate.len(),
                    words = candidate.split_whitespace().count(),
                    "Isolated Pi title reply parsed"
                );
            }
            "agent_settled" => break,
            "agent_end" if value.get("willRetry") != Some(&Value::Bool(true)) => {
                ended = true;
            }
            "auto_retry_start" | "auto_compaction_start" => return None,
            _ => {}
        }
    }
    title.or_else(|| parse_title_candidate(&streamed_text))
}

async fn next_line<R: AsyncRead + Unpin>(
    output: &mut BufReader<R>,
    ended: bool,
) -> Option<Vec<u8>> {
    let mut oversized = false;
    loop {
        let mut line = Vec::new();
        let mut part = (&mut *output).take(MAX_LINE_BYTES);
        let read = part.read_until(b'\n', &mut line);
        let read = if ended {
            tokio::time::timeout(AGENT_SETTLED_GRACE, read).await.ok()?
        } else {
            read.await
        };
        let bytes = read.ok().filter(|bytes| *bytes > 0)?;
        let complete = line.last() == Some(&b'\n') || (bytes as u64) < MAX_LINE_BYTES;
        if complete && !oversized {
            return Some(line);
        }
        oversized = !complete;
    }
}

fn looks_like_refusal_or_answer(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    [
        "i cannot",
        "i can't",
        "i am unable",
        "i'm unable",
        "i am sorry",
        "i'm sorry",
        "sorry,",
        "sorry ",
        "as an ai",
        "sure,",
        "sure!",
        "certainly",
        "of course",
        "here is",
        "here's",
        "let me ",
        "to do that",
        "you can ",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn parse_title_candidate(raw: &str) -> Option<String> {
    if looks_like_refusal_or_answer(raw) {
        return None;
    }
    if let Some(title) = sage_acp_core::generated_title(raw) {
        return Some(title);
    }
    let cleaned = normalize_title_wrapper(raw);
    if cleaned.is_empty() || looks_like_refusal_or_answer(&cleaned) {
        return None;
    }
    if let Some(t) = sage_acp_core::generated_title(&cleaned) {
        return Some(t);
    }
    // Z3: when the model writes a chatty multi-sentence answer despite the system prompt,
    // derive a clean short title from its first sentence/clause (capped to 6 words / 50 chars).
    let first_sentence = cleaned
        .split(['.', '!', '?', ';', '\n'])
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or(&cleaned);
    let mut derived = String::new();
    for word in first_sentence.split_whitespace().take(6) {
        let w = word.trim_matches(['"', '\'', '`', '*', '_', ',', ':']);
        if w.is_empty() {
            continue;
        }
        let gap = if derived.is_empty() { "" } else { " " };
        if derived.len() + gap.len() + w.len() > 50 {
            break;
        }
        derived.push_str(gap);
        derived.push_str(w);
    }
    sage_acp_core::generated_title(&derived)
}

fn normalize_title_wrapper(raw: &str) -> String {
    let mut lines = raw.lines().map(str::trim);
    let first_line = lines.find(|line| !line.is_empty()).unwrap_or("");
    let line = first_line.trim_start_matches('#').trim();
    let mut s = ["Title:", "title:", "Chat title:", "Chat Title:"]
        .iter()
        .find_map(|prefix| line.strip_prefix(prefix))
        .map_or(line, str::trim);
    for delim in ["**", "__", "`", "\"", "'"] {
        if let Some(inner) = s.strip_prefix(delim).and_then(|t| t.strip_suffix(delim)) {
            s = inner.trim();
        }
    }
    s.to_owned()
}
