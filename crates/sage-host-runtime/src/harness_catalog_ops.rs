//! Harness catalog definitions, binary/config overrides, and custom ACP agent registration.

use std::ffi::OsStr;
use std::path::{Component, Path};

use sage_acp_core::{
    CustomAcpAgent, ProbeLimits, clean_display_path, is_local_probe_root, known_harness_spec,
    run_bounded_command_with_env, validate_override_file,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_host_protocol::event::HostEvent;
use sage_workbench_store::{CustomAcpAgentDraft, HarnessOverride};

use crate::harness_discovery::VerifiedHarnessBinary;
use crate::local_engine::LocalHostEngine;

const MAX_CONFIG_DIR_BYTES: usize = 1024;

impl LocalHostEngine {
    pub fn harness_definitions(&self) -> Vec<HarnessDefinition> {
        self.inner.harnesses.onboarding_definitions()
    }

    pub fn models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner.harnesses.models(harness_id).unwrap_or_default()
    }

    pub fn known_models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner
            .harnesses
            .known_models(harness_id)
            .unwrap_or_default()
    }

    pub fn verify_harness_binary_path(
        &self,
        raw: &str,
        harness_id: Option<&str>,
    ) -> AppResult<VerifiedHarnessBinary> {
        let trimmed = raw.trim();
        let canonical = validate_override_file(Path::new(trimmed))
            .map_err(|msg| AppError::InvalidRequest(msg.to_owned()))?;
        let resolved_path = clean_display_path(&canonical);
        let extra_env = harness_id
            .and_then(known_harness_spec)
            .map_or(&[][..], |spec| spec.launch_env);
        let output = run_bounded_command_with_env(
            &canonical,
            &[OsStr::new("--version")],
            None,
            extra_env,
            ProbeLimits::PRODUCTION,
        )
        .ok_or_else(|| {
            AppError::InvalidRequest(
                "Executable did not succeed on `--version` (non-zero exit or timed out).".into(),
            )
        })?;
        let version_output = first_output_line(&output.stdout.bytes)
            .or_else(|| first_output_line(&output.stderr.bytes))
            .ok_or_else(|| {
                AppError::InvalidRequest(
                    "Executable produced no version output on `--version`.".into(),
                )
            })?;
        Ok(VerifiedHarnessBinary {
            resolved_path,
            version_output,
        })
    }

    pub fn harness_overrides(&self) -> Vec<HarnessOverride> {
        self.settings().harness_overrides().unwrap_or_default()
    }

    pub fn save_harness_override(
        &self,
        harness_id: &str,
        binary_path: Option<&str>,
        config_dir: Option<&str>,
    ) -> AppResult<Vec<HarnessOverride>> {
        if known_harness_spec(harness_id).is_none() {
            return Err(AppError::InvalidRequest(format!(
                "Unknown curated harness '{harness_id}'."
            )));
        }
        let clean_bin = binary_path.map(str::trim).filter(|s| !s.is_empty());
        let clean_cfg = config_dir.map(str::trim).filter(|s| !s.is_empty());
        let existing = self
            .settings()
            .harness_overrides()
            .ok()
            .and_then(|list| list.into_iter().find(|o| o.harness_id == harness_id));

        let validated_bin = if let Some(bin) = clean_bin {
            if existing.as_ref().and_then(|o| o.binary_path.as_deref()) == Some(bin) {
                Some(bin.to_owned())
            } else {
                let verified = self.verify_harness_binary_path(bin, Some(harness_id))?;
                Some(verified.resolved_path)
            }
        } else {
            None
        };
        let validated_cfg = if let Some(dir) = clean_cfg {
            if existing.as_ref().and_then(|o| o.config_dir.as_deref()) == Some(dir) {
                Some(dir.to_owned())
            } else {
                let supports_cfg = self
                    .harness_definitions()
                    .iter()
                    .find(|h| h.id == harness_id)
                    .and_then(|h| h.config_dir_env_var.as_ref())
                    .is_some();
                if !supports_cfg {
                    return Err(AppError::InvalidRequest(format!(
                        "Harness '{harness_id}' does not support a config directory override."
                    )));
                }
                Some(validate_config_dir(dir)?)
            }
        } else {
            None
        };

        let saved = self.settings().set_harness_override(
            harness_id,
            validated_bin.as_deref(),
            validated_cfg.as_deref(),
        )?;
        self.spawn_harness_discovery();
        Ok(saved)
    }

    pub fn custom_acp_agents(&self) -> Vec<CustomAcpAgent> {
        self.settings().custom_acp_agents().unwrap_or_default()
    }

    pub fn save_custom_acp_agent(
        &self,
        draft: CustomAcpAgentDraft,
    ) -> AppResult<Vec<CustomAcpAgent>> {
        let exe = Path::new(draft.executable.trim());
        sage_acp_service::check_custom_acp_executable(exe)
            .map_err(|refusal| AppError::InvalidRequest(refusal.message().to_owned()))?;
        let _lock = self.inner.harnesses.lock_rediscovery();
        self.settings().save_custom_acp_agent(&draft)?;
        let agents = self.settings().custom_acp_agents()?;
        self.inner
            .harnesses
            .binding_registry()
            .apply_custom_acp_agents(&agents);
        self.emit(HostEvent::HarnessesUpdated);
        Ok(agents)
    }

    pub fn remove_custom_acp_agent(&self, id: &str) -> AppResult<Vec<CustomAcpAgent>> {
        let _lock = self.inner.harnesses.lock_rediscovery();
        self.settings().remove_custom_acp_agent(id)?;
        let agents = self.settings().custom_acp_agents()?;
        self.inner
            .harnesses
            .binding_registry()
            .apply_custom_acp_agents(&agents);
        self.emit(HostEvent::HarnessesUpdated);
        Ok(agents)
    }
}

fn validate_config_dir(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_CONFIG_DIR_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::InvalidRequest(
            "Config directory must be a non-empty path up to 1024 characters.".into(),
        ));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || !is_local_probe_root(path)
    {
        return Err(AppError::InvalidRequest(
            "Config directory must be an absolute local path without relative segments.".into(),
        ));
    }
    let mut existing = Some(path);
    while let Some(cur) = existing {
        if cur.symlink_metadata().is_ok() {
            break;
        }
        existing = cur.parent();
    }
    let Some(anchor) = existing else {
        return Err(AppError::InvalidRequest(
            "Config directory has no existing local parent directory.".into(),
        ));
    };
    let mut check = Some(anchor);
    while let Some(cur) = check {
        let meta = cur.symlink_metadata().map_err(|_| {
            AppError::InvalidRequest("Could not inspect config directory on disk.".into())
        })?;
        if meta.file_type().is_symlink() || is_reparse_point(&meta) {
            return Err(AppError::InvalidRequest(
                "Config directory cannot traverse symlinks or junctions.".into(),
            ));
        }
        if !meta.is_dir() {
            return Err(AppError::InvalidRequest(
                "Config directory path points to a file, not a directory.".into(),
            ));
        }
        check = cur.parent();
    }
    let canonical = anchor.canonicalize().map_err(|_| {
        AppError::InvalidRequest("Could not resolve config directory on disk.".into())
    })?;
    if !is_local_probe_root(&canonical) {
        return Err(AppError::InvalidRequest(
            "Resolved config directory leaves local storage.".into(),
        ));
    }
    if anchor == path {
        Ok(clean_display_path(&canonical))
    } else if let Ok(rel) = path.strip_prefix(anchor) {
        Ok(clean_display_path(&canonical.join(rel)))
    } else {
        Ok(clean_display_path(path))
    }
}

#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

fn first_output_line(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            let mut s: String = line.chars().take(120).collect();
            if line.chars().count() > 120 {
                s.push('…');
            }
            s
        })
}
