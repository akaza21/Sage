//! Prioritized, concurrency-capped, fingerprint-cached harness prewarming (`#1436`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use sage_core::sync::lock;
use sage_harness_catalog::HarnessProbeFingerprint;
use sage_host_protocol::event::HostEvent;

use crate::local_engine::{EngineInner, LocalHostEngine};

const MAX_PERSISTED_FINGERPRINT_BYTES: usize = 512;

/// Stable persisted fingerprint excluding the in-memory ephemeral `|auth=<epoch>` suffix so
/// unchanged warm reopens hit SQLite cache with 0 CLI subprocess launches (`#1436`).
pub(crate) fn persisted_probe_fingerprint(fp: &HarnessProbeFingerprint) -> String {
    let stable_scope = fp
        .scope_key
        .rsplit_once("|auth=")
        .map_or(fp.scope_key.as_str(), |(prefix, _)| prefix);
    let raw = format!(
        "v1|{}|{}|{}|{}|{}",
        fp.harness_id,
        fp.executable.as_deref().unwrap_or(""),
        fp.version.as_deref().unwrap_or(""),
        fp.config_dir.as_deref().unwrap_or(""),
        stable_scope,
    );
    if raw.len() <= MAX_PERSISTED_FINGERPRINT_BYTES {
        return raw;
    }
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for &b in raw.as_bytes() {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    format!("v1:h:{}:{hash:032x}", fp.harness_id)
}

fn probe_auth_epoch(fp: &HarnessProbeFingerprint) -> &str {
    fp.scope_key
        .rsplit_once("|auth=")
        .map_or("0", |(_, epoch)| epoch)
}

impl LocalHostEngine {
    pub fn set_preferred_harness_id(&self, harness_id: Option<String>) {
        *lock(&self.inner.preferred_harness_id) = harness_id;
    }

    pub fn preferred_harness_id(&self) -> Option<String> {
        lock(&self.inner.preferred_harness_id).clone()
    }

    /// Persists freshly probed models together with the harness's current probe fingerprint
    /// and records the in-process auth epoch so warm reopens skip redundant probes (`#1436`).
    pub fn remember_probed_harness_models(
        &self,
        harness_id: &str,
        models: &[sage_domain::harness::ModelOption],
    ) {
        if models.is_empty() {
            return;
        }
        let now = sage_core::time::now_millis();
        if let Some(fp) = self.inner.harnesses.probe_fingerprint(harness_id) {
            let fp_key = persisted_probe_fingerprint(&fp);
            let _ = self
                .settings()
                .remember_harness_models_with_fingerprint(harness_id, models, now, &fp_key);
            lock(&self.inner.last_persisted_harness_auth)
                .insert(harness_id.to_owned(), probe_auth_epoch(&fp).to_owned());
        } else {
            let _ = self
                .settings()
                .remember_harness_models(harness_id, models, now);
        }
    }

    pub fn spawn_prewarm_available_harnesses(&self) {
        self.spawn_prewarm_available_harnesses_inner(self.preferred_harness_id(), false);
    }

    pub fn spawn_prewarm_available_harnesses_with_preferred(&self, preferred: Option<String>) {
        if let Some(ref hid) = preferred {
            self.set_preferred_harness_id(Some(hid.clone()));
        }
        self.spawn_prewarm_available_harnesses_inner(preferred, false);
    }

    /// Runs prioritized, concurrency-capped (`MAX_SPECULATIVE_PROBES = 2`), single-flight
    /// prewarming synchronously, skipping unchanged fingerprint-cached harnesses unless
    /// `force_refresh` is true or in-process auth changed (`#1436`).
    pub fn prewarm_available_harnesses_blocking(
        &self,
        preferred_harness_id: Option<&str>,
        force_refresh: bool,
    ) {
        self.inner.harnesses.prewarm_available_harnesses(
            preferred_harness_id,
            |hid, fp_opt| {
                if force_refresh {
                    return true;
                }
                let Some(fp) = fp_opt else {
                    return true;
                };
                let auth_epoch = probe_auth_epoch(fp);
                if auth_epoch != "0"
                    && lock(&self.inner.last_persisted_harness_auth)
                        .get(hid)
                        .map(String::as_str)
                        != Some(auth_epoch)
                {
                    return true;
                }
                let fp_key = persisted_probe_fingerprint(fp);
                match self
                    .settings()
                    .remembered_harness_models_for_fingerprint(hid, &fp_key)
                {
                    Ok(Some(cached)) if !cached.is_empty() => {
                        self.emit(HostEvent::HarnessModelsReady {
                            harness_id: hid.to_owned(),
                            models: cached,
                        });
                        false
                    }
                    _ => true,
                }
            },
            |hid, models| {
                self.remember_probed_harness_models(hid, &models);
                self.emit(HostEvent::HarnessModelsReady {
                    harness_id: hid.to_owned(),
                    models,
                });
                if self.record_probed_commands_changed(hid) {
                    self.emit(HostEvent::CommandsChanged);
                }
            },
        );
    }

    /// Re-runs prewarm after sign-in without letting an earlier in-flight prewarm drop it;
    /// unchanged harnesses still hit SQLite fingerprint cache while the signed-in harness re-probes.
    pub(crate) fn spawn_prewarm_after_sign_in(&self, harness_id: String) {
        let engine = self.clone();
        let _ = std::thread::Builder::new()
            .name("sage-harness-prewarm".to_owned())
            .spawn(move || {
                engine.prewarm_available_harnesses_blocking(Some(&harness_id), false);
            });
    }

    pub(crate) fn spawn_prewarm_available_harnesses_inner(
        &self,
        preferred_harness_id: Option<String>,
        force_refresh: bool,
    ) {
        if !force_refresh
            && self
                .inner
                .harness_prewarm_in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        struct PrewarmGuard {
            inner: Arc<EngineInner>,
            owns_flag: bool,
        }
        impl Drop for PrewarmGuard {
            fn drop(&mut self) {
                if self.owns_flag {
                    self.inner
                        .harness_prewarm_in_flight
                        .store(false, Ordering::Release);
                }
            }
        }
        let owns_flag = !force_refresh;
        let guard = PrewarmGuard {
            inner: Arc::clone(&self.inner),
            owns_flag,
        };
        let engine = self.clone();
        let spawned = std::thread::Builder::new()
            .name("sage-harness-prewarm".to_owned())
            .spawn(move || {
                let _guard = guard;
                engine.prewarm_available_harnesses_blocking(
                    preferred_harness_id.as_deref(),
                    force_refresh,
                );
            })
            .is_ok();
        if !spawned && owns_flag {
            self.inner
                .harness_prewarm_in_flight
                .store(false, Ordering::Release);
        }
    }
}
