//! Per-harness binary path and config directory overrides.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use crate::{
    harness_discovery::{
        clean_display_path, is_local_probe_root, known_harness_spec, revalidate_harness_version,
        validate_override_file,
    },
    harnesses::HarnessCatalog,
    settings_store::{HarnessOverride, SettingsStore},
    state::AppState,
};

const MAX_CONFIG_DIR_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BinaryPathValidationResult {
    pub(crate) valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolved_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

#[tauri::command]
pub(crate) async fn get_harness_overrides(
    state: State<'_, AppState>,
) -> Result<Vec<HarnessOverride>, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.harness_overrides()
    })
    .await
}

#[tauri::command]
pub(crate) async fn validate_harness_binary_path(
    harness_id: String,
    binary_path: String,
) -> Result<BinaryPathValidationResult, String> {
    tauri::async_runtime::spawn_blocking(move || validate_binary_path(&harness_id, &binary_path))
        .await
        .map_err(|_| "Validating binary path stopped unexpectedly.".to_owned())
}

#[tauri::command]
pub(crate) async fn set_harness_override(
    app: AppHandle,
    harness_id: String,
    binary_path: Option<String>,
    config_dir: Option<String>,
) -> Result<Vec<HarnessOverride>, String> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let updated = {
            let state = handle.state::<AppState>();
            save_override(
                &state,
                &harness_id,
                binary_path.as_deref(),
                config_dir.as_deref(),
            )?
        };
        AppState::rediscover_harnesses(&handle);
        Ok(updated)
    })
    .await
    .map_err(|_| "Saving harness override stopped unexpectedly.".to_owned())?
}

pub(crate) fn apply_saved(state: &AppState) {
    apply_saved_to_catalog(&state.settings, &state.harnesses);
}

pub(crate) fn apply_saved_to_catalog(settings: &SettingsStore, harnesses: &HarnessCatalog) {
    let Ok(overrides) = settings.harness_overrides() else {
        return;
    };
    let mut config_dirs = BTreeMap::new();
    for entry in overrides {
        let Some(spec) = known_harness_spec(&entry.harness_id) else {
            continue;
        };
        if spec.config_dir_env_var.is_some()
            && let Some(dir) = entry.config_dir
        {
            config_dirs.insert(entry.harness_id, dir);
        }
    }
    harnesses.apply_overrides(config_dirs);
}

pub(crate) fn binary_overrides(settings: &SettingsStore) -> HashMap<String, PathBuf> {
    settings
        .harness_overrides()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            entry
                .binary_path
                .map(|path| (entry.harness_id, PathBuf::from(path)))
        })
        .collect()
}

pub(crate) fn validate_binary_path(
    harness_id: &str,
    binary_path: &str,
) -> BinaryPathValidationResult {
    if known_harness_spec(harness_id).is_none() {
        return BinaryPathValidationResult {
            valid: false,
            resolved_path: None,
            version: None,
            error: Some("Unknown harness identifier.".to_owned()),
        };
    }
    let trimmed = binary_path.trim();
    if trimmed.is_empty() {
        return BinaryPathValidationResult {
            valid: false,
            resolved_path: None,
            version: None,
            error: Some("Binary path cannot be empty.".to_owned()),
        };
    }
    match validate_override_file(Path::new(trimmed)) {
        Ok(canonical) => {
            let resolved_path = clean_display_path(&canonical);
            let version = revalidate_harness_version(harness_id, &canonical);
            BinaryPathValidationResult {
                valid: true,
                resolved_path: Some(resolved_path),
                version,
                error: None,
            }
        }
        Err(error) => BinaryPathValidationResult {
            valid: false,
            resolved_path: None,
            version: None,
            error: Some(error.to_owned()),
        },
    }
}

pub(crate) fn save_override(
    state: &AppState,
    harness_id: &str,
    binary_path: Option<&str>,
    config_dir: Option<&str>,
) -> Result<Vec<HarnessOverride>, String> {
    let spec =
        known_harness_spec(harness_id).ok_or_else(|| "Unknown harness identifier.".to_owned())?;

    let validated_binary = match binary_path.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => {
            let canonical = validate_override_file(Path::new(raw))?;
            Some(clean_display_path(&canonical))
        }
        None => None,
    };

    let validated_config = match config_dir.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => {
            if spec.config_dir_env_var.is_none() {
                return Err(format!(
                    "{} does not support a config directory override.",
                    spec.id
                ));
            }
            Some(validate_config_dir(raw)?)
        }
        None => None,
    };

    let updated = state
        .settings
        .set_harness_override(
            spec.id,
            validated_binary.as_deref(),
            validated_config.as_deref(),
        )
        .map_err(|error| error.to_string())?;
    apply_saved(state);
    Ok(updated)
}

fn validate_config_dir(raw: &str) -> Result<String, String> {
    if raw.len() > MAX_CONFIG_DIR_BYTES || raw.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return Err("Config directory path is invalid.".to_owned());
    }
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err("Config directory must be a local path, not a network or UNC path.".to_owned());
    }
    let path = Path::new(raw);
    if !is_local_probe_root(path)
        || path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err("Config directory must be an explicit local absolute path.".to_owned());
    }
    match std::fs::metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err("Config directory path points to a file, not a directory.".to_owned());
            }
            let canonical = path
                .canonicalize()
                .map_err(|_| "Could not resolve config directory path.".to_owned())?;
            let canonical_meta = canonical
                .symlink_metadata()
                .map_err(|_| "Could not inspect resolved config directory.".to_owned())?;
            if !canonical_meta.is_dir()
                || canonical_meta.file_type().is_symlink()
                || !is_local_probe_root(&canonical)
            {
                return Err("Config directory must resolve to a local directory.".to_owned());
            }
            Ok(clean_display_path(&canonical))
        }
        Err(_) => {
            let existing_ancestor = path.ancestors().skip(1).find(|ancestor| ancestor.exists());
            let Some(ancestor) = existing_ancestor else {
                return Err("Config directory parent path does not exist.".to_owned());
            };
            if !ancestor.is_dir() || !is_local_probe_root(ancestor) {
                return Err("Config directory parent must be a local directory.".to_owned());
            }
            Ok(raw.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{save_override, validate_binary_path};
    use crate::state::AppState;

    #[test]
    fn validate_binary_path_probes_version_and_rejects_bad_paths() {
        let dir =
            std::env::temp_dir().join(format!("sage-validate-override-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(windows) { "codex.cmd" } else { "codex" };
        let exe = dir.join(name);
        #[cfg(windows)]
        fs::write(&exe, "@echo off\r\necho codex-cli 0.167.1\r\n").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(&exe, "#!/bin/sh\necho codex-cli 0.167.1\n").unwrap();
            let mut perms = fs::metadata(&exe).unwrap().permissions();
            perms.set_mode(0o700);
            fs::set_permissions(&exe, perms).unwrap();
        }

        let ok = validate_binary_path("codex", exe.to_str().unwrap());
        assert!(ok.valid, "expected valid result: {ok:?}");
        assert_eq!(ok.version.as_deref(), Some("0.167.1"));
        assert!(ok.resolved_path.is_some());

        let missing = validate_binary_path("codex", dir.join("missing.cmd").to_str().unwrap());
        assert!(!missing.valid);
        assert!(missing.error.is_some());

        let unknown = validate_binary_path("unknown-harness", exe.to_str().unwrap());
        assert!(!unknown.valid);

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn save_override_persists_validates_config_dir_and_resets() {
        let dir = std::env::temp_dir().join(format!("sage-save-override-{}", uuid::Uuid::new_v4()));
        let cfg_dir = dir.join("claude-profile");
        fs::create_dir_all(&cfg_dir).unwrap();
        let exe_name = if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        };
        let exe = dir.join(exe_name);
        #[cfg(windows)]
        fs::write(&exe, "@echo off\r\necho 2.1.12 (Claude Code)\r\n").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(&exe, "#!/bin/sh\necho '2.1.12 (Claude Code)'\n").unwrap();
            let mut perms = fs::metadata(&exe).unwrap().permissions();
            perms.set_mode(0o700);
            fs::set_permissions(&exe, perms).unwrap();
        }

        let state = AppState::new(
            crate::database::open_database(std::path::Path::new(":memory:")).unwrap(),
        );
        let saved = save_override(
            &state,
            "claude-code",
            Some(exe.to_str().unwrap()),
            Some(cfg_dir.to_str().unwrap()),
        )
        .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].harness_id, "claude-code");
        assert!(saved[0].binary_path.is_some());
        assert!(saved[0].config_dir.is_some());

        // Unsupported config_dir for pi must be rejected.
        assert!(save_override(&state, "pi", None, Some(cfg_dir.to_str().unwrap())).is_err());
        // Existing file as configDir must be rejected.
        assert!(save_override(&state, "codex", None, Some(exe.to_str().unwrap())).is_err());

        let cleared = save_override(&state, "claude-code", None, None).unwrap();
        assert!(cleared.is_empty());
        fs::remove_dir_all(dir).ok();
    }
}
