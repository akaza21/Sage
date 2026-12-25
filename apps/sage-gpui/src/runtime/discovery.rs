//! 2-phase CLI harness discovery, cache-invalidating Refresh, parallel model pre-warming,
//! and interactive harness sign-in helpers.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use sage_acp_service::{QuotaProbeTrigger, StandardAcpAuthOutcome, execute_standard_auth};

use super::{BackendEvent, BackendRuntime};

/// Outcome of an interactive sign-in request initiated from Onboarding, Settings, or Composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessSignInAction {
    /// Standard ACP authentication succeeded directly in the background.
    Authenticated,
    /// Open Sage's integrated terminal and execute this exact sign-in command.
    RunInTerminal { command: String, hint: String },
}

impl BackendRuntime {
    /// Runs 2-phase CLI harness presence + version discovery synchronously.
    ///
    /// Phase 1 finds executables and marks them `detecting`; Phase 2 probes versions per binary
    /// using the persisted `DisplayVersionCache` and emits `HarnessesUpdated` as each settles.
    pub fn rediscover_harnesses_blocking(&self) {
        let _lock = self.inner.harnesses.lock_rediscovery();
        // SAFETY: Windows lets one thread change the environment while others read it.
        #[cfg(windows)]
        unsafe {
            sage_acp_core::complete_search_path();
        }
        let saved = self.inner.settings.harness_overrides().unwrap_or_default();
        let mut config_dirs = BTreeMap::new();
        let mut overrides: HashMap<String, PathBuf> = HashMap::new();
        for ov in saved {
            if let Some(dir) = ov.config_dir {
                config_dirs.insert(ov.harness_id.clone(), dir);
            }
            if let Some(path) = ov.binary_path {
                overrides.insert(ov.harness_id, PathBuf::from(path));
            }
        }
        self.inner.harnesses.apply_overrides(config_dirs);
        if let Ok(custom) = self.inner.settings.custom_acp_agents() {
            self.inner
                .harnesses
                .binding_registry()
                .apply_custom_acp_agents(&custom);
        }

        let presence =
            sage_acp_core::discover_installed_harness_presence_with_overrides(&overrides);
        self.inner
            .harnesses
            .apply_presence_with_sources(presence.clone());
        self.emit(BackendEvent::HarnessesUpdated);

        let discovered = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
            &presence,
            &self.inner.harness_version_cache,
            |(probed, source)| {
                self.inner
                    .harnesses
                    .apply_probed_with_source(probed, *source);
                self.emit(BackendEvent::HarnessesUpdated);
            },
        );
        self.inner
            .harnesses
            .apply_discovery_with_sources(discovered);
        // RC3: release the rediscovery lock before scheduling the one-time post-discovery
        // orphan pass so startup re-dispatch binding heals can never ABBA-deadlock on it.
        drop(_lock);
        self.reconcile_missing_delegation_bindings();
        self.emit(BackendEvent::HarnessesUpdated);
        self.spawn_prewarm_available_harnesses();
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::Background);
    }

    /// Window-focus drift check (`H4`): compares each discovered harness binary's
    /// `path + size + mtime` and runs no subprocess while nothing changed, except
    /// to see whether a signed-out Codex was signed in meanwhile. A changed binary is rediscovered
    /// in the background, which re-admits a drifted Antigravity or Pi before the next prompt; the
    /// changed harnesses' names come back for a quiet "updated" notice.
    pub fn recheck_harness_binaries(&self) -> Vec<String> {
        let changed = self.inner.harnesses.changed_harness_binaries();
        if changed.is_empty() {
            let codex = self.inner.harnesses.binding_registry().codex_admission();
            if codex.model_catalog().recheck_signed_out() {
                self.spawn_prewarm_available_harnesses();
            }
            return Vec::new();
        }
        self.spawn_harness_discovery();
        let definitions = self.harness_definitions();
        let name = |id: &str| {
            definitions
                .iter()
                .find(|d| d.id == id)
                .map(|d| d.name.clone())
        };
        changed.into_iter().filter_map(name).collect()
    }

    /// Runs non-blocking 2-phase CLI harness discovery on a background thread.
    pub fn spawn_harness_discovery(&self) {
        let rt = self.clone();
        std::thread::Builder::new()
            .name("sage-harness-discovery".into())
            .spawn(move || rt.rediscover_harnesses_blocking())
            .ok();
    }

    /// Invalidates all negative/cached model & usage probes, re-runs full discovery,
    /// then pre-warms models and quotas sequentially. Coalesces concurrent clicks (`P3-4`).
    pub fn spawn_refresh_harnesses_and_caches(&self) {
        use std::sync::atomic::Ordering;
        if self
            .inner
            .harness_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        struct ResetGuard(std::sync::Arc<super::RuntimeInner>);
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                self.0
                    .harness_refresh_in_flight
                    .store(false, Ordering::Release);
            }
        }
        let rt = self.clone();
        let spawned = std::thread::Builder::new()
            .name("sage-harness-refresh".into())
            .spawn(move || {
                let _guard = ResetGuard(std::sync::Arc::clone(&rt.inner));
                rt.inner.harness_version_cache.clear();
                rt.inner.harnesses.invalidate_probe_caches();
                rt.rediscover_harnesses_blocking();
                rt.emit(BackendEvent::HarnessRefreshFinished { error: None });
            });
        if spawned.is_err() {
            self.inner
                .harness_refresh_in_flight
                .store(false, Ordering::Release);
            self.emit(BackendEvent::HarnessRefreshFinished {
                error: Some("Couldn't start harness refresh.".into()),
            });
        }
    }

    /// Pre-warms model listings and probed commands for available harnesses in parallel off the
    /// UI thread so switching harnesses is instant, while skipping `usage_probe_on_demand_only`
    /// harnesses during unsolicited startup (`W4`).
    pub fn spawn_prewarm_available_harnesses(&self) {
        let ids: Vec<String> = self
            .inner
            .harnesses
            .available_harness_ids()
            .into_iter()
            .filter(|hid| {
                !sage_acp_core::known_harness_spec(hid)
                    .is_some_and(|spec| spec.usage_probe_on_demand_only)
            })
            .collect();
        if ids.is_empty() {
            return;
        }
        let rt = self.clone();
        std::thread::Builder::new()
            .name("sage-harness-prewarm".into())
            .spawn(move || {
                std::thread::scope(|scope| {
                    for hid in ids {
                        let rt = rt.clone();
                        scope.spawn(move || {
                            let models = rt.models_for_harness(&hid);
                            if !models.is_empty() {
                                let now = sage_core::time::now_millis();
                                let _ = rt
                                    .inner
                                    .settings
                                    .remember_harness_models(&hid, &models, now);
                                rt.emit(BackendEvent::HarnessModelsReady {
                                    harness_id: hid.clone(),
                                    models,
                                });
                            }
                            rt.record_probed_commands(&hid);
                            rt.emit(BackendEvent::CommandsChanged);
                        });
                    }
                });
            })
            .ok();
    }

    /// Initiates interactive sign-in for `harness_id`.
    ///
    /// Uses native ACP `authenticate` when offered by a standard ACP binding; otherwise
    /// returns the exact curated terminal sign-in command (e.g. `agy login`, `codex login`,
    /// `claude auth login`, `pi`) so the UI runs it directly inside Sage's terminal dock.
    pub fn start_harness_sign_in(&self, harness_id: &str) -> Result<HarnessSignInAction, String> {
        let def = self
            .harness_definitions()
            .into_iter()
            .find(|h| h.id == harness_id)
            .ok_or_else(|| format!("Unknown harness '{harness_id}'."))?;

        if let (Some(binding_id), Some(sign_in)) = (def.binding_id.as_deref(), def.sign_in.as_ref())
            && let Some(method) = sign_in.offered_methods.as_ref().and_then(|m| m.first())
        {
            match execute_standard_auth(
                self.inner.harnesses.binding_registry(),
                binding_id,
                &method.id,
            ) {
                Ok(StandardAcpAuthOutcome::Authenticated) => {
                    self.inner.harnesses.invalidate_probe_caches();
                    self.spawn_prewarm_available_harnesses();
                    self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::OnDemand {
                        harness_id: harness_id.to_owned(),
                    });
                    self.emit(BackendEvent::HarnessesUpdated);
                    return Ok(HarnessSignInAction::Authenticated);
                }
                Ok(StandardAcpAuthOutcome::TerminalLaunch(launch)) => {
                    let mut parts = vec![quote_shell_arg(&launch.executable.display().to_string())];
                    for arg in launch.args {
                        parts.push(quote_shell_arg(&arg.to_string_lossy()));
                    }
                    return Ok(HarnessSignInAction::RunInTerminal {
                        command: parts.join(" "),
                        hint: sign_in.hint.clone(),
                    });
                }
                Err(_) => {
                    // Fall through cleanly to the curated CLI sign-in command below.
                }
            }
        }

        if let Some(sign_in) = def.sign_in {
            let cmd = sign_in.command.trim();
            if !cmd.is_empty() {
                return Ok(HarnessSignInAction::RunInTerminal {
                    command: cmd.to_owned(),
                    hint: sign_in.hint,
                });
            }
        }
        Err(format!("No sign-in command configured for {}.", def.name))
    }
}

fn quote_shell_arg(raw: &str) -> String {
    if raw.contains(' ') && !raw.starts_with('"') {
        format!("\"{raw}\"")
    } else {
        raw.to_owned()
    }
}
