use std::{fmt::Debug, time::Instant};

pub fn failed(stage: &'static str, started: Instant, error: &impl Debug, state: impl Debug) {
    let elapsed_ms = started.elapsed().as_millis();
    tracing::warn!(stage, elapsed_ms, ?error, ?state, "ACP prompt failed");
}
