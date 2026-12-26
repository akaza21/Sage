//! 2-phase CLI harness discovery, cache refresh, parallel pre-warming, and sign-in.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use sage_acp_service::{QuotaProbeTrigger, StandardAcpAuthOutcome, execute_standard_auth};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;

use crate::local_engine::{EngineInner, LocalHostEngine};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessSignInAction {
    Authenticated,
    RunInTerminal { command: String, hint: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedHarnessBinary {
    pub resolved_path: String,
    pub version_output: String,
}

impl LocalHostEngine {
    pub fn rediscover_harnesses_blocking(&self) {
        let _lock = self.inner.harnesses.lock_rediscovery();
        // SAFETY: Windows lets one thread change the environment while others read it.
        #[cfg(windows)]
        unsafe {
            sage_acp_core::complete_search_path();
        }
        let saved = self.settings().harness_overrides().unwrap_or_default();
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
        if let Ok(custom) = self.settings().custom_acp_agents() {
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
        self.emit(HostEvent::HarnessesUpdated);

        let discovered = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
            &presence,
            &self.inner.harness_version_cache,
            |(probed, source)| {
                self.inner
                    .harnesses
                    .apply_probed_with_source(probed, *source);
                self.emit(HostEvent::HarnessesUpdated);
            },
        );
        self.inner
            .harnesses
            .apply_discovery_with_sources(discovered);
        drop(_lock);
        self.reconcile_missing_delegation_bindings();
        self.emit(HostEvent::HarnessesUpdated);
        self.spawn_prewarm_available_harnesses();
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::Background);
    }

    pub fn recheck_harness_binaries(&self) -> Vec<String> {
        let changed = self.inner.harnesses.changed_harness_binaries();
        if changed.is_empty() {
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

    pub fn spawn_harness_discovery(&self) {
        let engine = self.clone();
        std::thread::Builder::new()
            .name("sage-harness-discovery".into())
            .spawn(move || engine.rediscover_harnesses_blocking())
            .ok();
    }

    pub fn spawn_refresh_harnesses_and_caches(&self) {
        if self
            .inner
            .harness_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        struct ResetGuard(Arc<EngineInner>);
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                self.0
                    .harness_refresh_in_flight
                    .store(false, Ordering::Release);
            }
        }
        let engine = self.clone();
        let spawned = std::thread::Builder::new()
            .name("sage-harness-refresh".into())
            .spawn(move || {
                let _guard = ResetGuard(Arc::clone(&engine.inner));
                engine.inner.harness_version_cache.clear();
                engine.inner.harnesses.invalidate_probe_caches();
                engine.rediscover_harnesses_blocking();
                engine.emit(HostEvent::HarnessRefreshFinished { error: None });
            });
        if spawned.is_err() {
            self.inner
                .harness_refresh_in_flight
                .store(false, Ordering::Release);
            self.emit(HostEvent::HarnessRefreshFinished {
                error: Some("Couldn't start harness refresh.".into()),
            });
        }
    }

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
        let engine = self.clone();
        std::thread::Builder::new()
            .name("sage-harness-prewarm".into())
            .spawn(move || {
                std::thread::scope(|scope| {
                    for hid in ids {
                        let engine = engine.clone();
                        scope.spawn(move || {
                            let models = engine.models_for_harness(&hid);
                            if !models.is_empty() {
                                let now = sage_core::time::now_millis();
                                let _ = engine
                                    .settings()
                                    .remember_harness_models(&hid, &models, now);
                                engine.emit(HostEvent::HarnessModelsReady {
                                    harness_id: hid.clone(),
                                    models,
                                });
                            }
                            engine.record_probed_commands(&hid);
                            engine.emit(HostEvent::CommandsChanged);
                        });
                    }
                });
            })
            .ok();
    }

    pub fn start_harness_sign_in(&self, harness_id: &str) -> AppResult<HarnessSignInAction> {
        let def = self
            .harness_definitions()
            .into_iter()
            .find(|h| h.id == harness_id)
            .ok_or_else(|| AppError::InvalidRequest(format!("Unknown harness '{harness_id}'.")))?;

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
                    self.emit(HostEvent::HarnessesUpdated);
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
                Err(_) => {}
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
        Err(AppError::InvalidRequest(format!(
            "No sign-in command configured for {}.",
            def.name
        )))
    }
}

fn quote_shell_arg(raw: &str) -> String {
    if raw.contains(' ') && !raw.starts_with('"') {
        format!("\"{raw}\"")
    } else {
        raw.to_owned()
    }
}
