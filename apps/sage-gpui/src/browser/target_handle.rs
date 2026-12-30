//! RAII CDP target handles (shared persistent tab vs isolated sandbox) and adopted popup handles.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::chromium_launch::{LaunchedTarget, spawn_headless_target};
use super::profile::{prepare_browser_profile, prepare_ephemeral_profile};
use super::shared_host::{SharedBrowserHost, acquire_shared_host_tab};

/// Handle to a live Chromium popup target waiting to be attached by its new `BrowserPane` tab (`EE6`).
/// Dropping an unattached handle closes the Chromium target so no hidden page ever leaks (`P2-2`).
pub(crate) struct AdoptedPopupHandle {
    pub(super) host: Arc<SharedBrowserHost>,
    pub(super) target_id: String,
    pub(super) initial_url: String,
    attached: bool,
}

impl Drop for AdoptedPopupHandle {
    fn drop(&mut self) {
        if !self.attached {
            self.host.close_page_target(&self.target_id, None);
        }
    }
}

impl AdoptedPopupHandle {
    pub(super) fn new(
        host: Arc<SharedBrowserHost>,
        target_id: String,
        initial_url: String,
    ) -> Self {
        Self {
            host,
            target_id,
            initial_url,
            attached: false,
        }
    }

    pub(crate) fn initial_url(&self) -> Option<String> {
        let trimmed = self.initial_url.trim();
        (!trimmed.is_empty() && trimmed != "about:blank").then(|| trimmed.to_owned())
    }

    pub(super) fn attach(mut self) -> Result<BrowserTargetHandle, String> {
        let session_id = self.host.attach_existing_target_session(&self.target_id)?;
        self.attached = true;
        Ok(BrowserTargetHandle::SharedTab {
            host: Arc::clone(&self.host),
            target_id: self.target_id.clone(),
            session_id,
        })
    }
}

pub(super) enum BrowserTargetHandle {
    Isolated {
        target: LaunchedTarget,
        session_id: String,
    },
    SharedTab {
        host: Arc<SharedBrowserHost>,
        target_id: String,
        session_id: String,
    },
}

impl BrowserTargetHandle {
    pub(super) fn bus(&self) -> Arc<CdpPipeBus> {
        match self {
            Self::Isolated { target, .. } => Arc::clone(&target.bus),
            Self::SharedTab { host, .. } => host.bus(),
        }
    }

    pub(super) fn session_id(&self) -> &str {
        match self {
            Self::Isolated { session_id, .. } | Self::SharedTab { session_id, .. } => session_id,
        }
    }

    pub(super) fn shared_host_and_target(&self) -> Option<(Arc<SharedBrowserHost>, String)> {
        match self {
            Self::SharedTab {
                host, target_id, ..
            } => Some((Arc::clone(host), target_id.clone())),
            Self::Isolated { .. } => None,
        }
    }
}

impl Drop for BrowserTargetHandle {
    fn drop(&mut self) {
        match self {
            Self::Isolated { target, session_id } => {
                target.bus.unregister_session(session_id);
            }
            Self::SharedTab {
                host,
                target_id,
                session_id,
            } => {
                host.close_page_target(target_id, Some(session_id));
            }
        }
    }
}

fn attach_isolated_page(target: &LaunchedTarget) -> Result<String, String> {
    if let Some(sid) = target.bus.attach_first_page()? {
        return Ok(sid);
    }
    let created = target
        .bus
        .send_command(None, "Target.createTarget", json!({ "url": "about:blank" }))
        .map_err(|e| e.into_message())?;
    let target_id = created["targetId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Sandbox Chromium missing page targetId".to_owned())?;
    target.bus.attach_target_id(target_id)
}

/// Acquires a CDP page target over `--remote-debugging-pipe`: isolated ephemeral process for
/// HTML artifact sandboxes, or a fresh independent page target on the single shared Chromium
/// persistent profile for standard tabs. Returns `(handle, ephemeral_fallback_warning)`.
pub(super) fn acquire_browser_target(
    binary: &Path,
    width: u32,
    height: u32,
    display_scale: f64,
    artifact_sandbox_allowed_url: Option<&str>,
    sandbox_allow_audio: bool,
    persistent_profile_dir: Option<&Path>,
    proxy_socks5_port: Option<u16>,
) -> Result<(BrowserTargetHandle, bool), String> {
    if artifact_sandbox_allowed_url.is_some() {
        let target = spawn_headless_target(
            binary,
            width,
            height,
            None,
            artifact_sandbox_allowed_url,
            sandbox_allow_audio,
            None,
            None,
        )?;
        let session_id = attach_isolated_page(&target)?;
        if let Some(ua) = target.version_info["userAgent"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            let _ = target.bus.send_command_async(
                Some(&session_id),
                "Emulation.setUserAgentOverride",
                json!({ "userAgent": ua.replace("HeadlessChrome/", "Chrome/") }),
            );
        }
        return Ok((BrowserTargetHandle::Isolated { target, session_id }, false));
    }
    if let Some(port) = proxy_socks5_port.filter(|&p| p > 0) {
        let (profile, ephemeral_fallback) = match persistent_profile_dir {
            Some(dir) => prepare_browser_profile(dir)?,
            None => (prepare_ephemeral_profile()?, false),
        };
        let target = spawn_headless_target(
            binary,
            width.clamp(240, 4096),
            height.clamp(240, 4096),
            Some(display_scale),
            None,
            false,
            Some(profile),
            Some(port),
        )?;
        let session_id = attach_isolated_page(&target)?;
        return Ok((
            BrowserTargetHandle::Isolated { target, session_id },
            ephemeral_fallback,
        ));
    }
    let (host, target_id, session_id, warn) =
        acquire_shared_host_tab(binary, width, height, display_scale, persistent_profile_dir)?;
    Ok((
        BrowserTargetHandle::SharedTab {
            host,
            target_id,
            session_id,
        },
        warn,
    ))
}

impl CdpPipeBus {
    fn attach_first_page(&self) -> Result<Option<String>, String> {
        let targets = self
            .send_command(None, "Target.getTargets", json!({}))
            .map_err(CdpError::into_message)?;
        let page = targets["targetInfos"].as_array().and_then(|infos| {
            infos
                .iter()
                .find(|t| t["type"].as_str() == Some("page"))
                .and_then(|t| t["targetId"].as_str())
                .filter(|id| !id.is_empty())
        });
        page.map(|id| self.attach_target_id(id)).transpose()
    }
}
