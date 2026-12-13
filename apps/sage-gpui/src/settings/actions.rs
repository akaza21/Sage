//! Section selection, state synchronization, and persisted mutations for `SettingsView`.

use gpui::{Context, Window};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{NewChatDefaults, UiTheme};

use super::SettingsView;
use super::nav::SettingsSection;
use crate::runtime::{BackendRuntime, ExternalVaultProvider, probe_external_vault_clis};
use crate::state::WorkbenchState;
use crate::theme::DarkThemePreset;

pub(super) fn harness_signature(harnesses: &[HarnessDefinition]) -> Vec<(String, String)> {
    harnesses
        .iter()
        .map(|h| (h.id.clone(), h.install_state.clone()))
        .collect()
}

impl SettingsView {
    pub(super) fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.active_section = section;
        self.confirm_delete_pinned = None;
        self.confirm_delete_credential = None;
        self.confirm_delete_all_passwords = false;
        match section {
            SettingsSection::Harnesses => {
                let (current_harness, sig) = {
                    let s = self.state.read(cx);
                    (
                        s.selected_harness_id.clone(),
                        harness_signature(&s.harnesses),
                    )
                };
                if (!self.harness_models_loaded
                    || self.harness_models_for != current_harness
                    || self.harness_signature != sig)
                    && !self.harness_models_loading
                {
                    self.refresh_harness_models(cx);
                } else {
                    cx.notify();
                }
            }
            SettingsSection::Resources => {
                if self.resource_snapshot.is_none() && !self.resources_loading {
                    self.refresh_resources(cx);
                } else {
                    cx.notify();
                }
            }
            SettingsSection::Browser => {
                let current_project = self
                    .state
                    .read(cx)
                    .active_project
                    .as_ref()
                    .map(|p| p.id.clone());
                if (!self.pinned_apps_loaded || self.pinned_project_id != current_project)
                    && !self.pinned_apps_loading
                {
                    self.refresh_pinned_apps(cx);
                } else {
                    cx.notify();
                }
            }
            SettingsSection::Passwords => {
                if self.passwords_overview.is_none() && !self.passwords_loading {
                    self.refresh_passwords_section(cx);
                } else {
                    cx.notify();
                }
            }
            SettingsSection::Voice => {
                if self.voice_probe.is_none() && !self.voice_loading {
                    self.refresh_voice_status(cx);
                } else {
                    cx.notify();
                }
            }
            SettingsSection::Appearance
            | SettingsSection::Editor
            | SettingsSection::Shortcuts
            | SettingsSection::Chats
            | SettingsSection::Data => cx.notify(),
        }
    }

    pub(super) fn sync_for_state_change(&mut self, cx: &mut Context<Self>) {
        match self.active_section {
            SettingsSection::Harnesses => {
                let (current_harness, sig) = {
                    let s = self.state.read(cx);
                    (
                        s.selected_harness_id.clone(),
                        harness_signature(&s.harnesses),
                    )
                };
                if (!self.harness_models_loaded
                    || self.harness_models_for != current_harness
                    || self.harness_signature != sig)
                    && !self.harness_models_loading
                {
                    self.refresh_harness_models(cx);
                    return;
                }
            }
            SettingsSection::Browser => {
                let current_project = self
                    .state
                    .read(cx)
                    .active_project
                    .as_ref()
                    .map(|p| p.id.clone());
                if self.pinned_project_id != current_project && !self.pinned_apps_loading {
                    self.refresh_pinned_apps(cx);
                    return;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn apply_theme_preset(
        &mut self,
        next: UiTheme,
        preset: DarkThemePreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.set_theme_and_preset(next, preset, Some(window), cx);
        });
        cx.notify();
    }

    pub(super) fn save_local_device_name(&mut self, cx: &mut Context<Self>) {
        let raw = self.device_name_input.read(cx).value().trim().to_owned();
        let custom = (!raw.is_empty()).then_some(raw);
        self.state.update(cx, |s, cx| {
            let _ = s.rename_local_device(custom.as_deref(), cx);
        });
    }

    pub(super) fn reset_local_device_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ok, detected) = self.state.update(cx, |s, cx| {
            let ok = s.rename_local_device(None, cx);
            (ok, s.local_device_name().to_owned())
        });
        if ok {
            self.device_name_input
                .update(cx, |inp, cx| inp.set_value(detected, window, cx));
        }
    }

    pub(super) fn toggle_state_bool(
        &mut self,
        field: fn(&mut WorkbenchState) -> &mut bool,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            let slot = field(s);
            *slot = !*slot;
            cx.notify();
        });
    }

    pub(super) fn rediscover_harnesses(&mut self, cx: &mut Context<Self>) {
        self.state.read(cx).runtime.spawn_harness_discovery();
        self.push_pw_toast("Rediscovering installed harnesses...", false, cx);
    }

    pub(super) fn select_default_harness(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let (runtime, sig) = {
            let s = self.state.read(cx);
            (s.runtime.clone(), harness_signature(&s.harnesses))
        };
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        let save_res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
            harness_id: Some(harness_id.clone()),
            model_id: None,
            effort: None,
        });
        self.harness_models.clear();
        self.harness_models_for = Some(harness_id.clone());
        self.harness_signature = sig;
        self.harness_models_loaded = false;
        self.harness_models_loading = true;
        self.state.update(cx, |s, cx| {
            s.selected_harness_id = Some(harness_id.clone());
            s.selected_model_id = None;
            s.selected_effort = None;
            if s.selected_access_mode
                == Some(sage_acp_protocol::access_mode::SessionAccessMode::FullAccess)
            {
                s.selected_access_mode = None;
            }
            if let Err(err) = save_res {
                s.push_toast(format!("Failed to save default harness: {err}"), true);
            }
            cx.notify();
        });
        cx.notify();

        let probe_runtime = runtime.clone();
        let probe_harness = harness_id.clone();
        self.models_task = Some(cx.spawn(async move |this, cx| {
            let models = cx
                .background_executor()
                .spawn(async move { probe_runtime.models_for_harness(&probe_harness) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.models_seq != seq {
                    return;
                }
                let default_model = ModelOption::launched(&models, None).map(|m| m.id.clone());
                this.harness_models = models;
                this.harness_models_loaded = true;
                this.harness_models_loading = false;
                this.models_task = None;
                let mut persist_model = None;
                this.state.update(cx, |s, cx| {
                    if s.selected_harness_id.as_deref() == Some(harness_id.as_str())
                        && s.selected_model_id.is_none()
                    {
                        s.selected_model_id = default_model.clone();
                        persist_model = default_model;
                    }
                    cx.notify();
                });
                if let Some(model_id) = persist_model {
                    let res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
                        harness_id: Some(harness_id),
                        model_id: Some(model_id),
                        effort: None,
                    });
                    if let Err(err) = res {
                        this.state.update(cx, |s, cx| {
                            s.push_toast(format!("Failed to save default model: {err}"), true);
                            cx.notify();
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn select_default_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let (runtime, harness_id) = {
            let s = self.state.read(cx);
            (s.runtime.clone(), s.selected_harness_id.clone())
        };
        self.state.update(cx, |s, cx| {
            s.select_model(model_id.clone(), cx);
        });
        if let Some(harness_id) = harness_id {
            let res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: Some(model_id),
                effort: None,
            });
            if let Err(err) = res {
                self.push_pw_toast(format!("Failed to save default model: {err}"), true, cx);
            }
        }
    }

    pub(super) fn set_voice_idle_unload(
        &mut self,
        idle_unload_secs: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let mut next = self.voice_prefs.clone();
        next.idle_unload_secs = idle_unload_secs;
        match runtime.settings().set_voice_preferences(next) {
            Ok(saved) => {
                self.voice_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                self.push_pw_toast(format!("Failed to save voice settings: {err}"), true, cx);
            }
        }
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
        self.passwords_loading = true;
        if probe_clis {
            self.confirm_delete_credential = None;
            self.confirm_delete_all_passwords = false;
        }
        cx.notify();
        self.passwords_load_task = Some(cx.spawn(async move |this, cx| {
            let (provider, statuses, overview) = cx
                .background_executor()
                .spawn(async move {
                    let provider = probe_clis.then(|| runtime.vault_provider());
                    let statuses = probe_clis.then(probe_external_vault_clis);
                    let overview = runtime
                        .passwords()
                        .overview(&query)
                        .map_err(|e| e.to_string());
                    (provider, statuses, overview)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.passwords_seq != seq {
                    return;
                }
                if let Some(p) = provider {
                    this.vault_provider = p;
                }
                if let Some(s) = statuses {
                    this.cli_statuses = s;
                }
                match overview {
                    Ok(ov) => {
                        this.passwords_overview = Some(ov);
                        this.passwords_error = None;
                    }
                    Err(err) => this.passwords_error = Some(err),
                }
                this.passwords_loading = false;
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
        self.vault_provider = provider;
        match self.state.read(cx).runtime.set_vault_provider(provider) {
            Ok(()) => self.push_pw_toast(
                format!("Autofill provider: {}", provider.label()),
                false,
                cx,
            ),
            Err(err) => self.push_pw_toast(err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn run_vault_op(
        &mut self,
        work: impl FnOnce(BackendRuntime) -> Result<(), String> + Send + 'static,
        ok_msg: &'static str,
        clear_csv: bool,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        if self.passwords_op_busy {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        self.confirm_delete_credential = None;
        self.confirm_delete_all_passwords = false;
        self.passwords_op_busy = true;
        cx.notify();
        self.passwords_op_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { work(runtime) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.passwords_op_busy = false;
                this.passwords_op_task = None;
                match res {
                    Ok(()) => {
                        if clear_csv {
                            this.passwords_can_delete_csv = false;
                        }
                        this.push_pw_toast(ok_msg, false, cx);
                        if refresh {
                            this.refresh_passwords_overview(cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Err(err) => {
                        this.push_pw_toast(err, true, cx);
                        cx.notify();
                    }
                }
            });
        }));
    }

    pub(super) fn push_pw_toast(
        &self,
        msg: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        let text = msg.into();
        self.state.update(cx, |s, cx| {
            s.push_toast(text, is_error);
            cx.notify();
        });
    }
}
