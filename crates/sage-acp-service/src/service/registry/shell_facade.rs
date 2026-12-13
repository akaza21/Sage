use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
};

use sage_acp_core::{ImagePreview, InstalledHarness, KnownCommandTable, PromptImage, PromptImages};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::error::{AppError, AppResult};
use sage_core::limits::{
    ECHOED_PROMPT_IMAGE_TOTAL_BYTES, IMAGE_PREVIEW_BYTES, PROMPT_IMAGE_TOTAL_BYTES,
};

use super::BindingRegistry;

use crate::service::codex_boundary::{CodexAdmissionRefusal, CustomExecutableRefusal};

pub fn canonical_access_binding_key(binding_id: &str) -> &str {
    if binding_id == sage_binding_claude::LEGACY_CLAUDE_BINDING_ID {
        sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID
    } else {
        binding_id
    }
}

pub fn prompt_image_bounds(binding_id: &str) -> (sage_images::Bounds, usize) {
    if matches!(
        binding_id,
        sage_binding_codex::CODEX_BINDING_ID | sage_binding_pi::native_admission::PI_BINDING_ID
    ) {
        (
            sage_images::ECHOED_PROMPT_IMAGE_BOUNDS,
            ECHOED_PROMPT_IMAGE_TOTAL_BYTES,
        )
    } else {
        (sage_images::PROMPT_IMAGE_BOUNDS, PROMPT_IMAGE_TOTAL_BYTES)
    }
}

pub fn requires_prompt_image_echo_fit(binding_id: &str) -> bool {
    binding_id == sage_binding_codex::CODEX_BINDING_ID
}

/// Transcodes an OS clipboard BMP payload (e.g. Windows `CF_DIB` screenshots) to PNG bytes.
pub fn transcode_clipboard_bmp_to_png(bmp_bytes: &[u8]) -> AppResult<Vec<u8>> {
    sage_images::bmp_to_png(bmp_bytes)
}

/// Normalizes user-attached raster images against `binding_id`'s prompt bounds and builds
/// `PromptImages` with bounded transcript previews ready for wire delivery.
pub fn prepare_prompt_images(
    binding_id: &str,
    raw: &[(ImageMediaType, Vec<u8>)],
) -> AppResult<PromptImages> {
    if raw.is_empty() {
        return Ok(PromptImages::default());
    }
    let (bounds, total_limit) = prompt_image_bounds(binding_id);
    let mut prepared = Vec::with_capacity(raw.len());
    for (media_type, bytes) in raw {
        let normalized = sage_images::normalize_image(*media_type, bytes, bounds)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let preview = if normalized.bytes.len() <= IMAGE_PREVIEW_BYTES {
            ImagePreview::Full
        } else if let Ok(thumb) = sage_images::normalize_image(
            normalized.media_type,
            &normalized.bytes,
            sage_images::PREVIEW_IMAGE_BOUNDS,
        ) {
            ImagePreview::Thumbnail(thumb.media_type, thumb.bytes)
        } else {
            ImagePreview::Unavailable
        };
        prepared.push(PromptImage {
            media_type: normalized.media_type,
            bytes: normalized.bytes,
            preview,
        });
    }
    sage_acp_core::admit_sizes(prepared.iter().map(|i| i.bytes.len()), total_limit)
        .map_err(|e| AppError::InvalidRequest(e.message()))?;
    Ok(PromptImages(Arc::new(prepared)))
}

pub fn check_custom_acp_executable(path: &Path) -> Result<(), CustomExecutableRefusal> {
    sage_binding_acp::check_custom_executable(path)
        .map(drop)
        .map_err(CustomExecutableRefusal::from)
}

pub fn known_commands(id: &str) -> Option<fn() -> &'static KnownCommandTable> {
    match id {
        "codex" => Some(sage_binding_codex::known_commands),
        "claude-code" => Some(sage_binding_claude::known_commands),
        "pi" => Some(sage_binding_pi::known_commands),
        _ => None,
    }
}

pub fn use_pi_bridge_profile_copy(resources: Option<PathBuf>, profile_dir: PathBuf) {
    sage_binding_pi::bridge::install::use_profile_copy(resources, profile_dir);
}

pub fn pi_bridge_checkout_root() -> Option<PathBuf> {
    sage_binding_pi::bridge::install::checkout_root()
}

pub fn observe_codex_host_present() -> bool {
    sage_binding_codex::observe_codex_host_presence().is_present()
}

impl BindingRegistry {
    pub fn refresh_codex(&self) -> Result<(), CodexAdmissionRefusal> {
        self.codex_admission()
            .refresh()
            .map(drop)
            .map_err(CodexAdmissionRefusal::from)
    }

    pub fn claude_auth_environment(&self) -> Option<Vec<(OsString, OsString)>> {
        if !self.claude_sdk_admission().is_available() {
            return None;
        }
        let mut env = sage_binding_claude::sdk::launch_environment();
        if let Some(config_dir) = self.config_dir("claude-code") {
            env.retain(|(key, _)| key != "CLAUDE_CONFIG_DIR");
            env.push((
                OsString::from("CLAUDE_CONFIG_DIR"),
                OsString::from(config_dir),
            ));
        }
        Some(env)
    }

    pub fn admit_discovered_codex(&self, discovered: Option<&InstalledHarness>) {
        if sage_binding_codex::admit_discovered_codex_with_config_dir(
            self.codex_admission(),
            discovered.cloned(),
            self.config_dir("codex").as_deref(),
        ) {
            let _ = self.codex_admission().refresh();
        }
    }
}
