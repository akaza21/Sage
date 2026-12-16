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
    loop {
        let mut line = Vec::new();
        let bytes = read_bounded_line(&mut output, &mut line, ended).await;
        match bytes {
            LineRead::Eof => return title.or_else(|| parse_title_candidate(&streamed_text)),
            LineRead::Oversized => {
                if drain_until_newline(&mut output).await == 0 {
                    return title.or_else(|| parse_title_candidate(&streamed_text));
                }
                continue;
            }
            LineRead::Timeout => return title.or_else(|| parse_title_candidate(&streamed_text)),
            LineRead::Line => {}
        }
        let trimmed = trim_ascii_whitespace(&line);
        if trimmed.is_empty() || !trimmed.starts_with(b"{") {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(trimmed) else {
            continue;
        };
        let Some(kind) = value.get("type").and_then(serde_json::Value::as_str) else {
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
            "response" if value.get("success") != Some(&serde_json::Value::Bool(true)) => {
                tracing::info!(command = ?value.get("command"), "Isolated Pi title RPC rejected");
                return None;
            }
            "message_end" if value["message"]["role"] == "assistant" => {
                let message = &value["message"];
                let stop = message
                    .get("stopReason")
                    .and_then(serde_json::Value::as_str);
                if !matches!(stop, Some("stop" | "end_turn")) {
                    tracing::info!(reason = ?stop, "Isolated Pi title assistant failed");
                    return None;
                }
                let mut text = String::new();
                if let Some(blocks) = message["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "text"
                            && let Some(part) = block["text"].as_str()
                        {
                            if text.len() + part.len() > MAX_TITLE_RAW_BYTES {
                                return None;
                            }
                            text.push_str(part);
                        }
                    }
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
            "agent_settled" => return title.or_else(|| parse_title_candidate(&streamed_text)),
            "agent_end" if value.get("willRetry") != Some(&serde_json::Value::Bool(true)) => {
                ended = true;
            }
            "auto_retry_start" | "auto_compaction_start" => return None,
            _ => {}
        }
    }
}

enum LineRead {
    Line,
    Oversized,
    Eof,
    Timeout,
}

async fn read_bounded_line<R: AsyncRead + Unpin>(
    output: &mut BufReader<R>,
    line: &mut Vec<u8>,
    ended: bool,
) -> LineRead {
    let mut reader = output.take(MAX_LINE_BYTES);
    let fut = reader.read_until(b'\n', line);
    let res = if ended {
        match tokio::time::timeout(AGENT_SETTLED_GRACE, fut).await {
            Ok(r) => r,
            Err(_) => return LineRead::Timeout,
        }
    } else {
        fut.await
    };
    let Ok(bytes) = res else {
        return LineRead::Eof;
    };
    if bytes == 0 {
        return LineRead::Eof;
    }
    if line.last() != Some(&b'\n') && (bytes as u64) >= MAX_LINE_BYTES {
        return LineRead::Oversized;
    }
    LineRead::Line
}

async fn drain_until_newline<R: AsyncRead + Unpin>(output: &mut BufReader<R>) -> usize {
    let mut total = 0usize;
    let mut sink = Vec::new();
    loop {
        sink.clear();
        let Ok(n) = output
            .take(MAX_LINE_BYTES)
            .read_until(b'\n', &mut sink)
            .await
        else {
            return total;
        };
        total += n;
        if n == 0 || sink.last() == Some(&b'\n') {
            return total;
        }
    }
}

fn trim_ascii_whitespace(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    &bytes[start..end]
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
    if let Some(t) = sage_acp_core::generated_title(raw) {
        return Some(t);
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
        let next_len = derived.len() + usize::from(!derived.is_empty()) + w.len();
        if next_len > 50 {
            break;
        }
        if !derived.is_empty() {
            derived.push(' ');
        }
        derived.push_str(w);
    }
    sage_acp_core::generated_title(&derived)
}

fn normalize_title_wrapper(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut s = first_line.trim_start_matches('#').trim();
    for prefix in ["Title:", "title:", "Chat title:", "Chat Title:"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
            break;
        }
    }
    for delim in ["**", "__", "`", "\"", "'"] {
        if let Some(inner) = s.strip_prefix(delim).and_then(|t| t.strip_suffix(delim)) {
            s = inner.trim();
        }
    }
    s.to_owned()
}
