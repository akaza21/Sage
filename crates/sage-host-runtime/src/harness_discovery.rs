//! 2-phase CLI harness discovery, cache refresh, parallel pre-warming, and sign-in.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use sage_acp_core::ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION;
use sage_acp_service::{QuotaProbeTrigger, StandardAcpAuthOutcome, execute_standard_auth};
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_domain::harness::{HarnessDefinition, HarnessInstallState};
use sage_harness_catalog::{UpdateSource, is_below, published_releases, update_sources};
use sage_host_protocol::event::HostEvent;

use crate::local_engine::{EngineInner, LocalHostEngine};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessSignInAction {
    Authenticated,
    RunInTerminal { command: String, hint: String },
}

fn signs_in_as_file(harness: &HarnessDefinition) -> bool {
    harness.id == "antigravity" && !sage_process::desktop::runs_on_the_desktop()
}

pub(crate) fn check_version_can_sign_in(harness: &HarnessDefinition) -> AppResult<()> {
    let version = harness.version.as_deref();
    if signs_in_as_file(harness) && is_below(version, ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION) {
        return Err(AppError::InvalidRequest(format!(
            "This version of {} can't sign in over SSH. Update it to {ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION} or newer on that host, then sign in.",
            harness.name
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedHarnessBinary {
    pub resolved_path: String,
    pub version_output: String,
}

impl LocalHostEngine {
    pub fn rediscover_harnesses_blocking(&self) {
        let _lock = self.inner.harnesses.lock_rediscovery();
        let overrides = self.harness_binary_overrides();
        self.installed_programs_changed(&overrides);
        let config_dirs = self
            .harness_overrides()
            .into_iter()
            .filter_map(|saved| Some((saved.harness_id, saved.config_dir?)))
            .collect();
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
        let updates = update_sources(discovered.iter().map(|(harness, _)| harness));
        self.inner
            .harnesses
            .apply_discovery_with_sources(discovered);
        drop(_lock);
        self.reconcile_missing_delegation_bindings();
        self.emit(HostEvent::HarnessesUpdated);
        self.spawn_prewarm_available_harnesses();
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::Background);
        self.spawn_update_check(updates);
    }

    fn spawn_update_check(&self, sources: Vec<UpdateSource>) {
        self.on_thread("sage-harness-updates", move |engine| {
            let harnesses = &engine.inner.harnesses;
            let enabled = || engine.settings().harness_update_check().unwrap_or(false);
            let ids: Vec<_> = sources.iter().map(|source| source.harness_id).collect();
            if enabled()
                && let Some(epoch) = harnesses.begin_update_check(&ids)
            {
                let live = harnesses.update_check_live(epoch, enabled);
                harnesses.finish_update_check(epoch, published_releases(&sources, &live));
                engine.emit(HostEvent::HarnessesUpdated);
            }
        });
    }

    fn on_thread(&self, name: &str, work: impl FnOnce(Self) + Send + 'static) -> bool {
        let engine = self.clone();
        let thread = std::thread::Builder::new().name(name.to_owned());
        thread.spawn(move || work(engine)).is_ok()
    }

    fn harness_binary_overrides(&self) -> HashMap<String, PathBuf> {
        self.harness_overrides()
            .into_iter()
            .filter_map(|saved| Some((saved.harness_id, saved.binary_path?.into())))
            .collect()
    }

    fn installed_programs_changed(&self, overrides: &HashMap<String, PathBuf>) -> bool {
        // SAFETY: Windows lets one thread change the environment while others read it.
        #[cfg(windows)]
        unsafe {
            sage_acp_core::complete_search_path();
        }
        let programs = sage_acp_core::installed_programs(overrides);
        let mut known = lock(&self.inner.installed_programs);
        let earlier = known.replace(programs);
        earlier.is_some() && earlier != *known
    }

    pub fn recheck_harness_binaries(&self) -> Vec<String> {
        if !self.installed_programs_changed(&self.harness_binary_overrides()) {
            let codex = self.inner.harnesses.binding_registry().codex_admission();
            if codex.model_catalog().recheck_signed_out() {
                self.spawn_prewarm_available_harnesses();
            }
            return Vec::new();
        }
        let before = self.harness_definitions();
        self.inner.harness_version_cache.clear();
        self.inner.harnesses.invalidate_probe_caches();
        self.rediscover_harnesses_blocking();
        self.harness_definitions()
            .into_iter()
            .filter_map(|now| {
                let earlier = before.iter().find(|earlier| earlier.id == now.id)?;
                let missing = |harness: &HarnessDefinition| {
                    harness.install_state == HarnessInstallState::NotInstalled.as_str()
                };
                let name = &now.name;
                match (missing(earlier), missing(&now)) {
                    (true, false) => Some(format!("{name} found")),
                    (false, true) => Some(format!("{name} is no longer installed")),
                    (false, false) if earlier.version != now.version => Some(format!(
                        "{name} updated · restart a chat's session to use it"
                    )),
                    _ => None,
                }
            })
            .collect()
    }

    pub fn spawn_harness_discovery(&self) {
        self.on_thread("sage-harness-discovery", move |engine| {
            engine.rediscover_harnesses_blocking()
        });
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
        let spawned = self.on_thread("sage-harness-refresh", |engine| {
            let _guard = ResetGuard(Arc::clone(&engine.inner));
            engine.inner.harness_version_cache.clear();
            engine.inner.harnesses.invalidate_probe_caches();
            engine.rediscover_harnesses_blocking();
            engine.emit(HostEvent::HarnessRefreshFinished { error: None });
        });
        if !spawned {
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
        self.on_thread("sage-harness-prewarm", move |engine| {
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
        });
    }

    pub fn start_harness_sign_in(&self, harness_id: &str) -> AppResult<HarnessSignInAction> {
        let def = self
            .harness_definitions()
            .into_iter()
            .find(|h| h.id == harness_id)
            .ok_or_else(|| AppError::InvalidRequest(format!("Unknown harness '{harness_id}'.")))?;

        check_version_can_sign_in(&def)?;
        if !signs_in_as_file(&def)
            && let (Some(binding_id), Some(sign_in)) =
                (def.binding_id.as_deref(), def.sign_in.as_ref())
            && let Some(method) = sign_in.offered_methods.as_ref().and_then(|m| m.first())
        {
            match execute_standard_auth(
                self.inner.harnesses.binding_registry(),
                binding_id,
                &method.id,
            ) {
                Ok(StandardAcpAuthOutcome::Authenticated) => {
                    self.harness_signed_in(harness_id);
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
