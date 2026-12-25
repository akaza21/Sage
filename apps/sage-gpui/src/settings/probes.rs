//! Background-executor probes (`Task<()>`) for `SettingsView` — zero I/O inside `render()`.

use std::time::Duration;

use gpui::Context;
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::actions::{harness_signature, should_poll_resources};
use super::voice::VoiceRuntimeStatus;
use crate::runtime::{BackendRuntime, ExternalVaultProvider, probe_external_vault_clis};
use crate::ui::toast;

/// Automatic background telemetry refresh cadence while Settings -> Resources is visible.
pub const RESOURCES_AUTO_POLL_INTERVAL_SECS: u64 = 3;

impl SettingsView {
    pub(super) fn default_harness_id<'a>(
        &self,
        harnesses: &'a [HarnessDefinition],
    ) -> Option<&'a str> {
        super::harness_readiness::resolve_displayed_default_harness_id(
            harnesses,
            &self.ui_appearance.disabled_harnesses,
            self.configured_default_harness_id.as_deref(),
        )
    }

    pub(super) fn effective_default_harness_id(&self, cx: &Context<Self>) -> Option<String> {
        let harnesses = &self.state.read(cx).harnesses;
        self.default_harness_id(harnesses).map(str::to_owned)
    }

    pub(super) fn refresh_harness_models(&mut self, cx: &mut Context<Self>) {
        let target_id = self.effective_default_harness_id(cx);
        let sig = harness_signature(&self.state.read(cx).harnesses);
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        self.harness_signature = sig;
        let Some(harness_id) = target_id else {
            self.harness_models.clear();
            self.harness_models_for = None;
            self.harness_models_loaded = true;
            self.harness_models_loading = false;
            self.models_task = None;
            cx.notify();
            return;
        };

        self.harness_models_for = Some(harness_id.clone());
        self.harness_models_loading = true;
        let asked = harness_id.clone();
        self.models_task = self.in_background(
            cx,
            move |runtime| runtime.models_for_harness(&asked),
            move |this, models, cx| {
                if this.models_seq != seq {
                    return;
                }
                if !models.is_empty() {
                    let cached = models.clone();
                    this.state.update(cx, |s, cx| {
                        s.cache_harness_models(harness_id, cached);
                        cx.notify();
                    });
                }
                this.harness_models = models;
                this.harness_models_loaded = true;
                this.harness_models_loading = false;
            },
        );
    }

    pub(super) fn sync_resources_auto_poll(&mut self, cx: &mut Context<Self>) {
        if !should_poll_resources(self.state.read(cx), self.active_section) {
            self.stop_resources_auto_poll();
            return;
        }
        if self.resource_poll_task.is_some() {
            return;
        }
        self.resource_poll_gen = self.resource_poll_gen.wrapping_add(1);
        let generation = self.resource_poll_gen;
        self.resource_poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(RESOURCES_AUTO_POLL_INTERVAL_SECS))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if view.resource_poll_gen != generation
                            || !should_poll_resources(view.state.read(cx), view.active_section)
                        {
                            view.resource_poll_task = None;
                            return false;
                        }
                        view.refresh_resources(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    pub(super) fn stop_resources_auto_poll(&mut self) {
        self.resource_poll_gen = self.resource_poll_gen.wrapping_add(1);
        self.resource_poll_task = None;
        self.resource_task = None;
        self.resources_loading = false;
    }

    pub(super) fn refresh_resources(&mut self, cx: &mut Context<Self>) {
        if self.resources_loading {
            return;
        }
        self.resources_loading = true;
        self.resource_task = self.in_background(
            cx,
            |runtime| {
                let terminals = runtime.terminals().active_session_count().unwrap_or(0);
                (runtime.sample_resources(), terminals)
            },
            |this, (snapshot, terminals), _| {
                this.resource_snapshot = Some(snapshot);
                this.active_terminals = terminals;
                this.resources_loading = false;
            },
        );
    }

    pub(super) fn refresh_pinned_apps(&mut self, cx: &mut Context<Self>) {
        let project_id = self.active_project_id(cx);
        self.pinned_project_id = project_id.clone();
        self.confirm_delete_pinned = None;
        self.pinned_apps_loading = true;
        self.browser_data
            .pinned_delay
            .start(cx, |view| &mut view.browser_data.pinned_delay);
        self.pinned_apps_task = self.in_background(
            cx,
            move |runtime| runtime.pinned_apps(project_id.as_deref()),
            |this, outcome, cx| {
                match outcome {
                    Ok((_, apps)) => this.pinned_apps = apps,
                    Err(err) => {
                        tracing::warn!(error = %err, "Failed to load pinned web apps");
                        let msg = format!("Could not load pinned apps: {err}");
                        toast(&this.state, msg, true, cx);
                    }
                }
                this.pinned_apps_loaded = true;
                this.pinned_apps_loading = false;
                this.browser_data.pinned_delay.reset();
            },
        );
    }

    pub(super) fn refresh_voice_status(&mut self, cx: &mut Context<Self>) {
        if self.voice_loading {
            return;
        }
        self.voice_loading = true;
        self.voice_task = self.in_background(
            cx,
            |runtime| {
                let prefs = runtime.settings().voice_preferences().unwrap_or_default();
                let probe = VoiceRuntimeStatus::probe(runtime.profile_dir());
                (prefs, probe, runtime.voice_input_devices())
            },
            |this, (prefs, probe, devices), _| {
                this.voice_prefs = prefs;
                this.voice_probe = Some(probe);
                this.voice_devices = devices;
                this.voice_loading = false;
            },
        );
    }

    pub(super) fn refresh_passwords_section(&mut self, cx: &mut Context<Self>) {
        self.load_passwords(true, cx);
    }

    pub(super) fn refresh_passwords_overview(&mut self, cx: &mut Context<Self>) {
        self.load_passwords(false, cx);
    }

    fn load_passwords(&mut self, probe_clis: bool, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let query = self.password_search_input.read(cx).value().to_string();
        self.passwords_seq = self.passwords_seq.wrapping_add(1);
        let seq = self.passwords_seq;
        if probe_clis {
            self.confirm_delete_credential = None;
            self.confirm_delete_all_passwords = false;
        }
        // W56-P3-10 / S-027: run local SQLite overview off the UI thread in a fast task so the
        // UI thread does zero DB I/O while slow external CLI probes run independently.
        let rt_local = runtime.clone();
        self.passwords_loading = self.passwords_overview.is_none();
        cx.notify();
        self.passwords_load_task = Some(cx.spawn(async move |this, cx| {
            let (provider, overview) = cx
                .background_executor()
                .spawn(async move {
                    let provider = probe_clis.then(|| rt_local.vault_provider());
                    let ov = rt_local
                        .passwords()
                        .overview(&query)
                        .map_err(|e| e.to_string());
                    (provider, ov)
                })
                .await;
            let keep = this
                .update(cx, |this, cx| {
                    if this.passwords_seq != seq {
                        return false;
                    }
                    if let Some(p) = provider {
                        this.vault_provider = p;
                    }
                    match overview {
                        Ok(ov) => {
                            this.passwords_overview = Some(ov);
                            this.passwords_error = None;
                        }
                        Err(err) => this.passwords_error = Some(err),
                    }
                    this.passwords_loading = false;
                    if !probe_clis {
                        this.passwords_load_task = None;
                    }
                    cx.notify();
                    probe_clis
                })
                .unwrap_or(false);
            if !keep {
                return;
            }
            let statuses = cx
                .background_executor()
                .spawn(async move { probe_external_vault_clis() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.passwords_seq != seq {
                    return;
                }
                this.cli_statuses = statuses;
                this.passwords_load_task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn select_vault_provider(
        &mut self,
        provider: ExternalVaultProvider,
        cx: &mut Context<Self>,
    ) {
        if provider != ExternalVaultProvider::LocalOnly
            && !self
                .cli_statuses
                .iter()
                .any(|s| s.provider == provider && s.available)
        {
            toast(
                &self.state,
                format!(
                    "{} CLI was not detected on PATH. Install it before relying on external autofill.",
                    provider.label()
                ),
                true,
                cx,
            );
        }
        self.vault_provider = provider;
        match self.state.read(cx).runtime.set_vault_provider(provider) {
            Ok(()) => {
                let msg = format!("Autofill provider: {}", provider.label());
                toast(&self.state, msg, false, cx)
            }
            Err(err) => toast(&self.state, err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn run_vault_op(
        &mut self,
        work: impl FnOnce(BackendRuntime) -> Result<(), String> + Send + 'static,
        ok_msg: &'static str,
        on_ok: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.passwords_op_busy, true) {
            return;
        }
        self.confirm_delete_credential = None;
        self.confirm_delete_all_passwords = false;
        self.passwords_op_task = self.in_background(cx, work, move |this, res, cx| {
            this.passwords_op_busy = false;
            match res {
                Ok(()) => {
                    toast(&this.state, ok_msg, false, cx);
                    on_ok(this, cx);
                }
                Err(err) => toast(&this.state, err, true, cx),
            }
        });
    }
}
