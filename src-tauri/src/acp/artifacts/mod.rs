#![cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "some artifact helpers are used only by the Windows build"
    )
)]

pub(crate) mod service;
#[cfg(windows)]
pub(crate) use service::SessionArtifactCapability;
