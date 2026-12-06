use std::{fmt::Debug, time::Instant};

#[cfg_attr(
    test,
    allow(
        clippy::print_stderr,
        reason = "lib tests may run without a tracing subscriber"
    )
)]
pub fn failed(stage: &'static str, started: Instant, error: &impl Debug, state: impl Debug) {
    let elapsed_ms = started.elapsed().as_millis();
    tracing::warn!(stage, elapsed_ms, ?error, ?state, "ACP prompt failed");
    #[cfg(test)]
    eprintln!(
        "ACP prompt failed: stage={stage} elapsed_ms={elapsed_ms} error={error:?} state={state:?}"
    );
}
