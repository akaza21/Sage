pub const MAX_QUOTA_HARNESSES: usize = 32;
pub const MAX_QUOTA_WINDOWS_PER_HARNESS: usize = 8;
pub const MAX_SPEND_ROWS: usize = 4096;
pub const SPEND_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
pub const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
pub const WEEK_MS: i64 = 7 * DAY_MS;
pub const MAX_BACKFILL_ROWS: usize = 512;
pub const MAX_SPEND_BUDGETS: usize = 32;
pub const MAX_PROVIDER_SUMMARIES: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub struct QuotaWindowInput {
    pub label: Option<String>,
    pub window_minutes: i64,
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HarnessQuotaRecord {
    pub harness_id: String,
    pub plan: Option<String>,
    pub limit_reached: bool,
    pub remaining_credits: Option<f64>,
    pub updated_at_ms: i64,
    pub windows: Vec<QuotaWindowInput>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnSpendInput {
    pub session_id: String,
    pub runtime_epoch: i64,
    pub turn_id: String,
    pub harness_id: String,
    pub provider_hint: Option<String>,
    pub model_id: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cost_usd: f64,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpendBudgetInput {
    pub provider_id: String,
    pub daily_usd_cap: Option<f64>,
    pub weekly_usd_cap: Option<f64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuotaWindowSummary {
    pub label: Option<String>,
    pub window_minutes: i64,
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HarnessQuotaSummary {
    pub harness_id: String,
    pub plan: Option<String>,
    pub limit_reached: bool,
    pub remaining_credits: Option<f64>,
    pub updated_at_ms: i64,
    pub windows: Vec<QuotaWindowSummary>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpendWindowTotals {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub turn_count: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderSpendSummary {
    pub provider_id: String,
    pub label: String,
    pub harnesses: Vec<String>,
    pub day: SpendWindowTotals,
    pub week: SpendWindowTotals,
    pub daily_usd_cap: Option<f64>,
    pub weekly_usd_cap: Option<f64>,
    pub last_recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderUsageSummary {
    pub quotas: Vec<HarnessQuotaSummary>,
    pub providers: Vec<ProviderSpendSummary>,
    pub updated_at_ms: i64,
}

pub fn derive_provider_from_model(
    model_id: Option<&str>,
    explicit_provider: Option<&str>,
    harness_id: Option<&str>,
) -> String {
    if let Some(provider) = explicit_provider.and_then(normalize_provider_alias) {
        return provider.to_string();
    }
    if let Some(model) = model_id.map(str::trim).filter(|value| !value.is_empty())
        && let Some(provider) = infer_provider_from_model_str(model)
    {
        return provider.to_string();
    }
    if let Some(harness) = harness_id.map(str::trim).filter(|value| !value.is_empty()) {
        return normalize_harness_fallback(harness);
    }
    "unknown".to_string()
}

pub fn provider_display_label(provider_id: &str) -> String {
    match provider_id {
        "anthropic" => "Anthropic".to_string(),
        "openai" => "OpenAI".to_string(),
        "google" => "Google".to_string(),
        "openrouter" => "OpenRouter".to_string(),
        "xai" => "xAI".to_string(),
        "deepseek" => "DeepSeek".to_string(),
        "mistral" => "Mistral".to_string(),
        "meta" => "Meta".to_string(),
        "qwen" => "Qwen".to_string(),
        "bedrock" => "Bedrock".to_string(),
        "groq" => "Groq".to_string(),
        "ollama" => "Ollama".to_string(),
        "together" => "Together".to_string(),
        "fireworks" => "Fireworks".to_string(),
        "cohere" => "Cohere".to_string(),
        "perplexity" => "Perplexity".to_string(),
        "copilot" => "Copilot".to_string(),
        "pi" => "Pi".to_string(),
        "opencode" => "OpenCode".to_string(),
        "unknown" => "Other".to_string(),
        other => title_case_token(other),
    }
}

pub(crate) fn normalize_provider_alias(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "unknown" {
        return None;
    }
    match lower.as_str() {
        "anthropic" | "claude" | "claude-code" | "claude-code-sdk" => Some("anthropic"),
        "openai" | "codex" | "chatgpt" => Some("openai"),
        "google" | "gemini" | "vertex" | "vertexai" | "google-ai-studio" => Some("google"),
        "openrouter" => Some("openrouter"),
        "xai" | "x-ai" | "grok" => Some("xai"),
        "deepseek" => Some("deepseek"),
        "mistral" | "mistralai" => Some("mistral"),
        "meta" | "meta-llama" | "llama" => Some("meta"),
        "qwen" | "alibaba" | "dashscope" => Some("qwen"),
        "bedrock" | "amazon-bedrock" | "aws-bedrock" => Some("bedrock"),
        "groq" => Some("groq"),
        "ollama" => Some("ollama"),
        "together" | "together-ai" | "togetherai" => Some("together"),
        "fireworks" | "fireworks-ai" => Some("fireworks"),
        "cohere" => Some("cohere"),
        "perplexity" => Some("perplexity"),
        "copilot" | "github-copilot" => Some("copilot"),
        _ if lower.starts_with("openai-") || lower.starts_with("openai:") => Some("openai"),
        _ if lower.starts_with("anthropic-") || lower.starts_with("anthropic:") => {
            Some("anthropic")
        }
        _ if lower.starts_with("google-") || lower.starts_with("google:") => Some("google"),
        _ if lower.starts_with("xai-") || lower.starts_with("x-ai-") => Some("xai"),
        _ if lower.starts_with("bedrock") => Some("bedrock"),
        _ => None,
    }
}

fn infer_provider_from_model_str(model: &str) -> Option<&'static str> {
    let lower = model.to_ascii_lowercase();
    if let Some((prefix, _rest)) = lower.split_once('/')
        && let Some(provider) = normalize_provider_alias(prefix)
    {
        return Some(provider);
    }
    if let Some((prefix, _rest)) = lower.split_once(':')
        && let Some(provider) = normalize_provider_alias(prefix)
    {
        return Some(provider);
    }
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    let stripped = tail
        .strip_prefix("us.")
        .or_else(|| tail.strip_prefix("eu."))
        .or_else(|| tail.strip_prefix("global."))
        .unwrap_or(tail);
    if stripped.contains("claude") {
        return Some("anthropic");
    }
    if stripped.starts_with("gpt-")
        || stripped.starts_with("gpt4")
        || stripped.starts_with("gpt5")
        || stripped.contains("chatgpt")
        || stripped.contains("codex")
        || matches_o_series(stripped)
    {
        return Some("openai");
    }
    if stripped.contains("gemini") || stripped.contains("gemma") {
        return Some("google");
    }
    if stripped.contains("grok") {
        return Some("xai");
    }
    if stripped.contains("deepseek") {
        return Some("deepseek");
    }
    if stripped.contains("mistral")
        || stripped.contains("mixtral")
        || stripped.contains("codestral")
        || stripped.contains("devstral")
        || stripped.contains("pixtral")
    {
        return Some("mistral");
    }
    if stripped.contains("llama") {
        return Some("meta");
    }
    if stripped.contains("qwen") {
        return Some("qwen");
    }
    if stripped.starts_with("command-") || stripped.starts_with("command_") {
        return Some("cohere");
    }
    if stripped.starts_with("sonar") {
        return Some("perplexity");
    }
    None
}

fn matches_o_series(name: &str) -> bool {
    for prefix in ["o1", "o3", "o4"] {
        if let Some(rest) = name.strip_prefix(prefix)
            && (rest.is_empty() || rest.starts_with('-') || rest.starts_with('.'))
        {
            return true;
        }
    }
    false
}

fn normalize_harness_fallback(harness: &str) -> String {
    if let Some(provider) = normalize_provider_alias(harness) {
        return provider.to_string();
    }
    let clean: String = harness
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(64)
        .collect();
    if clean.is_empty() {
        "unknown".to_string()
    } else {
        clean
    }
}

fn title_case_token(token: &str) -> String {
    token
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn clamp_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

pub(crate) fn sanitize_usd(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    }
}

pub(crate) fn sanitize_cap(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v > 0.0)
}

pub(crate) fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    let trimmed = input.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_string()
}
