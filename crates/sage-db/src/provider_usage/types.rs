use sage_core::text::clip_utf8;
pub const MAX_QUOTA_HARNESSES: usize = 32;
pub const MAX_QUOTA_WINDOWS_PER_HARNESS: usize = 8;
pub const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
pub const WEEK_MS: i64 = 7 * DAY_MS;
pub const SPEND_RETENTION_MS: i64 = WEEK_MS;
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
    let label = match provider_id {
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "google" => "Google",
        "openrouter" => "OpenRouter",
        "xai" => "xAI",
        "deepseek" => "DeepSeek",
        "mistral" => "Mistral",
        "meta" => "Meta",
        "qwen" => "Qwen",
        "bedrock" => "Bedrock",
        "groq" => "Groq",
        "ollama" => "Ollama",
        "together" => "Together",
        "fireworks" => "Fireworks",
        "cohere" => "Cohere",
        "perplexity" => "Perplexity",
        "copilot" => "Copilot",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        "unknown" => "Other",
        other => return title_case_token(other),
    };
    label.to_owned()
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

/// A provider with the starts and the parts of its models' names, first match first.
type ModelFamily = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

const MODEL_FAMILIES: &[ModelFamily] = &[
    ("anthropic", &[], &["claude"]),
    ("openai", &["gpt-", "gpt4", "gpt5"], &["chatgpt", "codex"]),
    ("google", &[], &["gemini", "gemma"]),
    ("xai", &[], &["grok"]),
    ("deepseek", &[], &["deepseek"]),
    (
        "mistral",
        &[],
        &["mistral", "mixtral", "codestral", "devstral", "pixtral"],
    ),
    ("meta", &[], &["llama"]),
    ("qwen", &[], &["qwen"]),
    ("cohere", &["command-", "command_"], &[]),
    ("perplexity", &["sonar"], &[]),
];

fn infer_provider_from_model_str(model: &str) -> Option<&'static str> {
    let lower = model.to_ascii_lowercase();
    let named = ['/', ':'].into_iter().find_map(|separator| {
        let (prefix, _) = lower.split_once(separator)?;
        normalize_provider_alias(prefix)
    });
    if named.is_some() {
        return named;
    }
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    let name = ["us.", "eu.", "global."]
        .iter()
        .find_map(|region| tail.strip_prefix(region))
        .unwrap_or(tail);
    MODEL_FAMILIES
        .iter()
        .find(|(provider, starts, parts)| {
            starts.iter().any(|start| name.starts_with(start))
                || parts.iter().any(|part| name.contains(part))
                || (*provider == "openai" && is_o_series(name))
        })
        .map(|(provider, ..)| *provider)
}

fn is_o_series(name: &str) -> bool {
    ["o1", "o3", "o4"]
        .iter()
        .filter_map(|series| name.strip_prefix(series))
        .any(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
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
    clip_utf8(input.trim(), max_bytes).to_string()
}

pub(crate) fn non_empty_utf8(input: Option<&str>, max_bytes: usize) -> Option<String> {
    input
        .map(|value| truncate_utf8(value, max_bytes))
        .filter(|value| !value.is_empty())
}
