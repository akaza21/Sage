//! Lazy per-host availability probe: `gh --version`, then
//! `gh auth status --hostname <host>`. No token is read, stored or logged;
//! `gh` keeps its own credential storage.

use std::ffi::OsString;

use super::{
    classify::{ForgeError, ForgeStatus, classify_failure},
    gh_process::{GhConfig, run_gh},
};

/// Probes one host. Hosts are validated by the caller.
pub(crate) async fn probe_host(config: &GhConfig, host: &str, now_ms: i64) -> ForgeStatus {
    match run_gh(config, &[OsString::from("--version")]).await {
        Err(error) => return status_for(&error, now_ms),
        Ok(output) if !output.success => return ForgeStatus::GhMissing,
        Ok(_) => {}
    }
    let args = ["auth", "status", "--hostname", host].map(OsString::from);
    match run_gh(config, &args).await {
        Ok(output) if output.success => ForgeStatus::Ready,
        Ok(output) => match classify_failure(&output.stderr) {
            ForgeError::Offline => ForgeStatus::Offline,
            ForgeError::RateLimited { reset_at_ms } => ForgeStatus::RateLimited {
                reset_at_ms: reset_at_ms.unwrap_or(now_ms + super::classify::DEFAULT_RATE_LIMIT_MS),
            },
            _ => ForgeStatus::NotAuthenticated,
        },
        Err(error) => status_for(&error, now_ms),
    }
}

fn status_for(error: &ForgeError, now_ms: i64) -> ForgeStatus {
    ForgeStatus::from_error(error, now_ms).unwrap_or(ForgeStatus::Offline)
}
