//! Section selection, state synchronization, and persisted mutations for `SettingsView`.

use gpui::{Context, Window};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{NewChatDefaults, UiTheme};

use super::SettingsView;
use super::nav::SettingsSection;
use crate::state::WorkbenchState;
use crate::theme::apply_sage_theme;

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
            SettingsSection::Voice => {
                if self.voice_probe.is_none() && !self.voice_loading {
                    self.refresh_voice_status(cx);
                } else {
                    cx.notify();
                }
            }
            SettingsSection::Appearance | SettingsSection::Shortcuts => cx.notify(),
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

    pub(super) fn apply_theme(
        &mut self,
        next: UiTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let mut appearance = runtime.settings().ui_appearance().unwrap_or_default();
        appearance.theme = next;
        match runtime.settings().set_ui_appearance(appearance) {
            Ok(_) => {
                apply_sage_theme(next, Some(window), cx);
                self.state.update(cx, |state, cx| {
                    state.theme = next;
                    cx.notify();
                });
                cx.notify();
            }
            Err(err) => {
                self.state.update(cx, |state, cx| {
                    state.push_toast(format!("Failed to save theme: {err}"), true);
                    cx.notify();
                });
            }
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
        let runtime = self.state.read(cx).runtime.clone();
        runtime.spawn_harness_discovery();
        self.state.update(cx, |state, cx| {
            state.push_toast("Rediscovering installed harnesses...", false);
            cx.notify();
        });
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
            s.selected_model_id = Some(model_id.clone());
            cx.notify();
        });
        if let Some(harness_id) = harness_id {
            let res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: Some(model_id),
                effort: None,
            });
            if let Err(err) = res {
                self.state.update(cx, |s, cx| {
                    s.push_toast(format!("Failed to save default model: {err}"), true);
                    cx.notify();
                });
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
                self.state.update(cx, |state, cx| {
                    state.push_toast(format!("Failed to save voice settings: {err}"), true);
                    cx.notify();
                });
            }
        }
    }
}
