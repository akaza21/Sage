use sage_acp_core::MessageFields;
use sage_acp_protocol::usage::TurnSpendReport;
use serde_json::{Map, Value};

use super::CodexAdapter;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct TokenCounts {
    input: u64,
    cached: u64,
    output: u64,
}

impl TokenCounts {
    fn read(usage: &Map<String, Value>) -> Self {
        let count = |key| usage.number(key).unwrap_or(0);
        Self {
            input: count("inputTokens"),
            cached: count("cachedInputTokens"),
            output: count("outputTokens"),
        }
    }

    fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(earlier.input)?,
            cached: self.cached.checked_sub(earlier.cached)?,
            output: self.output.checked_sub(earlier.output)?,
        })
    }
}

impl CodexAdapter {
    pub(crate) fn turn_spend(
        &mut self,
        turn_id: &str,
        params: &Map<String, Value>,
    ) -> Option<TurnSpendReport> {
        let usage = params.object("tokenUsage")?;
        let delta = if let Some(total) = usage.object("total") {
            let total = TokenCounts::read(total);
            let earlier = std::mem::replace(&mut self.usage_high_water, total);
            total.since(earlier).unwrap_or(total)
        } else {
            let last = usage.object("last")?;
            last.number("cachedInputTokens")
                .or_else(|| last.number("reasoningOutputTokens"))?;
            TokenCounts::read(last)
        };
        let (turn, spent) = &mut self.turn_spend;
        if turn != turn_id {
            (*turn, *spent) = (turn_id.to_owned(), TokenCounts::default());
        }
        let uncached = delta.input.saturating_sub(delta.cached);
        spent.input = spent.input.saturating_add(uncached);
        spent.output = spent.output.saturating_add(delta.output);
        spent.cached = spent.cached.saturating_add(delta.cached);
        (*spent != TokenCounts::default()).then(|| {
            TurnSpendReport {
                input_tokens: spent.input,
                output_tokens: spent.output,
                cache_read_tokens: spent.cached,
                cache_write_tokens: 0,
                cost_micros: None,
                model_id: None,
                provider_id: Some("openai".to_owned()),
            }
            .sanitized()
        })
    }
}
