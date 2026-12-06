use std::{fmt::Debug, time::Instant};

pub fn failed(stage: &'static str, started: Instant, error: &impl Debug, state: impl Debug) {
    let elapsed_ms = started.elapsed().as_millis();
    tracing::warn!(stage, elapsed_ms, ?error, ?state, "ACP prompt failed");
    #[cfg(test)]
    print_test_failure(stage, elapsed_ms, error, state);
}

#[cfg(test)]
fn print_test_failure(
    stage: &'static str,
    elapsed_ms: u128,
    error: &impl Debug,
    state: impl Debug,
) {
    eprintln!(
        "ACP prompt failed: stage={stage} elapsed_ms={elapsed_ms} error={error:?} state={state:?}"
    );
}
