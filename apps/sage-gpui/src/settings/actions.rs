//! Section selection, visibility-gated state synchronization, and persisted mutations for `SettingsView`.

use gpui::{Context, Window};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{NewChatDefaults, UiTheme};

use super::SettingsView;
use super::nav::SettingsSection;
use crate::state::{ActiveOverlay, EditorTabKind, WorkbenchState};
use crate::theme::DarkThemePreset;

pub(super) type HarnessSignatureKey = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Pure visibility predicate gating `SettingsView`'s `WorkbenchState` observer so hidden
/// Settings never re-render or perform sync work on background streaming/drag ticks.
pub fn is_settings_visible(state: &WorkbenchState) -> bool {
    match state.window_mode {
        WorkbenchWindowMode::Agent => matches!(state.overlay, Some(ActiveOverlay::SettingsModal)),
        WorkbenchWindowMode::Editor => state
            .active_editor_tab_id
            .as_deref()
            .and_then(|id| state.editor_tabs.iter().find(|t| t.id == id))
            .is_some_and(|t| matches!(t.kind, EditorTabKind::Settings)),
    }
}

pub(super) fn harness_signature(harnesses: &[HarnessDefinition]) -> Vec<HarnessSignatureKey> {
    harnesses
        .iter()
        .map(|h| {
            (
                h.id.clone(),
                h.install_state.clone(),
                h.version.clone(),
                h.resolved_path.clone(),
                h.sign_in.as_ref().map(|s| s.command.clone()),
            )
        })
        .collect()
}

impl SettingsView {
    pub(super) fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.active_section = section;
        self.confirm_delete_pinned = None;
        self.editing_pinned_app_id = None;
        self.confirm_delete_credential = None;
        self.confirm_delete_all_passwords = false;
        self.confirm_delete_archived = None;
        match section {
            SettingsSection::Harnesses | SettingsSection::Chats => {
                let (rt, current_harness, sig) = {
                    let s = self.state.read(cx);
                    (
                        s.runtime.clone(),
                        s.selected_harness_id.clone(),
                        harness_signature(&s.harnesses),
                    )
                };
                if section == SettingsSection::Harnesses {
                    self.harness_overrides = rt.harness_overrides();
                    self.custom_acp_agents = rt.custom_acp_agents();
                    self.harness_update_check =
                        rt.settings().harness_update_check().unwrap_or(true);
                }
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
            | SettingsSection::Data => cx.notify(),
        }
    }

    pub(super) fn sync_for_state_change(&mut self, cx: &mut Context<Self>) {
        let visible = is_settings_visible(self.state.read(cx));
        if !visible {
            self.was_visible = false;
            return;
        }
        let just_opened = !self.was_visible;
        self.was_visible = true;

        let (sec_rev, req_sec, pinned_rev, voice_rev, editor_settings) = {
            let s = self.state.read(cx);
            (
                s.settings_section_rev,
                s.requested_settings_section,
                s.pinned_apps_rev,
                s.voice_state.status_rev,
                s.editor_settings.clone(),
            )
        };
        self.editor_settings = editor_settings;
        if sec_rev != self.last_settings_section_rev {
            self.last_settings_section_rev = sec_rev;
            if let Some(target) = req_sec {
                self.select_section(target, cx);
                return;
            }
        }
        if just_opened {
            self.select_section(self.active_section, cx);
            return;
        }
        match self.active_section {
            SettingsSection::Harnesses | SettingsSection::Chats => {
                let (rt, current_harness, sig) = {
                    let s = self.state.read(cx);
                    (
                        s.runtime.clone(),
                        s.selected_harness_id.clone(),
                        harness_signature(&s.harnesses),
                    )
                };
                if self.harness_signature != sig {
                    self.rediscovering_harnesses = false;
                }
                if self.active_section == SettingsSection::Harnesses {
                    self.harness_overrides = rt.harness_overrides();
                    self.custom_acp_agents = rt.custom_acp_agents();
                }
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
                let rev_changed = pinned_rev != self.last_pinned_apps_rev;
                self.last_pinned_apps_rev = pinned_rev;
                if (self.pinned_project_id != current_project || rev_changed)
                    && !self.pinned_apps_loading
                {
                    self.refresh_pinned_apps(cx);
                    return;
                }
            }
            SettingsSection::Voice if voice_rev != self.last_voice_status_rev => {
                self.last_voice_status_rev = voice_rev;
                self.refresh_voice_status(cx);
                return;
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

    pub(super) fn set_harness_update_check(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_harness_update_check(enabled) {
            Ok(saved) => {
                self.harness_update_check = saved;
                if !saved {
                    runtime.harnesses().forget_published_releases();
                }
                cx.notify();
            }
            Err(err) => {
                self.push_pw_toast(format!("Failed to save update setting: {err}"), true, cx);
            }
        }
    }

    pub(super) fn rediscover_harnesses(&mut self, cx: &mut Context<Self>) {
        if self.rediscovering_harnesses {
            return;
        }
        self.rediscovering_harnesses = true;
        self.state
            .read(cx)
            .runtime
            .spawn_refresh_harnesses_and_caches();
        self.push_pw_toast("Refreshing harness discovery and caches…", false, cx);
        cx.notify();
    }

    pub(super) fn select_default_harness(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let (runtime, sig, state_str, effort) = {
            let s = self.state.read(cx);
            let h_state = s
                .harnesses
                .iter()
                .find(|h| h.id == harness_id)
                .map(|h| h.install_state.clone())
                .unwrap_or_default();
            (
                s.runtime.clone(),
                harness_signature(&s.harnesses),
                h_state,
                s.selected_effort.clone(),
            )
        };
        if matches!(state_str.as_str(), "notInstalled" | "unavailable") {
            self.push_pw_toast(
                "Install or configure this harness before setting it as default.",
                true,
                cx,
            );
            return;
        }
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        let save_res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
            harness_id: Some(harness_id.clone()),
            model_id: None,
            effort: effort.clone(),
        });
        self.harness_models.clear();
        self.harness_models_for = Some(harness_id.clone());
        self.harness_signature = sig;
        self.harness_models_loaded = false;
        self.harness_models_loading = true;
        self.state.update(cx, |s, cx| {
            let chat_key = s.active_chat_key();
            s.select_harness_for_chat(&chat_key, harness_id.clone(), cx);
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
                let cached = models.clone();
                this.harness_models = models;
                this.harness_models_loaded = true;
                this.harness_models_loading = false;
                this.models_task = None;
                let mut persist_model = None;
                this.state.update(cx, |s, cx| {
                    if !cached.is_empty() {
                        s.cache_harness_models(harness_id.clone(), cached);
                    }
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
                        effort,
                    });
                    if let Err(err) = res {
                        this.push_pw_toast(
                            format!("Failed to save default model: {err}"),
                            true,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn select_default_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let (runtime, harness_id, effort) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.selected_harness_id.clone(),
                s.selected_effort.clone(),
            )
        };
        self.state.update(cx, |s, cx| {
            let chat_key = s.active_chat_key();
            s.select_model_for_chat(&chat_key, model_id.clone(), cx);
        });
        if let Some(harness_id) = harness_id {
            let res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: Some(model_id),
                effort,
            });
            if let Err(err) = res {
                self.push_pw_toast(format!("Failed to save default model: {err}"), true, cx);
            }
        }
    }

    pub(super) fn select_default_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        let (runtime, harness_id, model_id) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.selected_harness_id.clone(),
                s.selected_model_id.clone(),
            )
        };
        self.state.update(cx, |s, cx| {
            let chat_key = s.active_chat_key();
            s.select_effort_for_chat(&chat_key, effort.clone(), cx);
        });
        if let Some(harness_id) = harness_id {
            let res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
                harness_id: Some(harness_id),
                model_id,
                effort,
            });
            if let Err(err) = res {
                self.push_pw_toast(format!("Failed to save default effort: {err}"), true, cx);
            }
        }
    }
}
