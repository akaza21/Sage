//! Section selection, visibility-gated state synchronization, and persisted mutations for `SettingsView`.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::NewChatDefaults;

use super::SettingsView;
use super::nav::SettingsSection;
use crate::state::{ActiveOverlay, EditorTabKind, WorkbenchState};
use crate::ui::toast;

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
        WorkbenchWindowMode::Surface | WorkbenchWindowMode::Agent => {
            matches!(state.overlay, Some(ActiveOverlay::SettingsModal))
        }
        WorkbenchWindowMode::Editor => state
            .active_editor_tab_id
            .as_deref()
            .and_then(|id| state.editor_tabs.iter().find(|t| t.id == id))
            .is_some_and(|t| matches!(t.kind, EditorTabKind::Settings)),
    }
}

/// Pure lifecycle gate for the 3-second Resources telemetry auto-poll loop.
pub fn should_poll_resources(state: &WorkbenchState, active_section: SettingsSection) -> bool {
    is_settings_visible(state) && active_section == SettingsSection::Resources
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
    pub(super) fn close_settings_view(&mut self, cx: &mut Context<Self>) {
        self.stop_resources_auto_poll();
        self.state.update(cx, |s, cx| match s.window_mode {
            WorkbenchWindowMode::Surface | WorkbenchWindowMode::Agent => {
                if matches!(s.overlay, Some(ActiveOverlay::SettingsModal)) {
                    s.overlay = None;
                    cx.notify();
                }
            }
            WorkbenchWindowMode::Editor => {
                let sid = s
                    .editor_tabs
                    .iter()
                    .find(|t| matches!(t.kind, EditorTabKind::Settings))
                    .map(|t| t.id.clone());
                match sid {
                    Some(id) => s.close_editor_tab(&id, cx),
                    None => s.set_window_mode(WorkbenchWindowMode::Agent, cx),
                }
            }
        });
    }

    fn apply_browser_settings_target(
        &mut self,
        target: Option<crate::state::BrowserSettingsTarget>,
    ) {
        use crate::state::BrowserSettingsTarget;
        match target.unwrap_or(BrowserSettingsTarget::General) {
            BrowserSettingsTarget::General => {
                self.browser_data.clear_modal_open = false;
                self.browser_data.pending_focus_history_search = false;
            }
            BrowserSettingsTarget::History => {
                self.browser_data.clear_modal_open = false;
                self.browser_data.pending_focus_history_search = true;
            }
            BrowserSettingsTarget::ClearData => {
                self.browser_data.clear_modal_open = true;
                self.browser_data.pending_focus_history_search = false;
            }
        }
    }

    pub(super) fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        if self.active_section != section {
            self.section_scroll
                .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        }
        self.active_section = section;
        self.confirm_delete_pinned = None;
        self.editing_pinned_app_id = None;
        self.confirm_delete_credential = None;
        self.confirm_delete_all_passwords = false;
        self.confirm_delete_archived = None;
        self.sync_resources_auto_poll(cx);
        match section {
            SettingsSection::Harnesses | SettingsSection::Chats => {
                let (rt, sig) = {
                    let s = self.state.read(cx);
                    (s.runtime.clone(), harness_signature(&s.harnesses))
                };
                let defaults = rt.settings().new_chat_defaults().ok();
                self.configured_default_harness_id =
                    defaults.as_ref().and_then(|d| d.harness_id.clone());
                self.configured_default_model_id =
                    defaults.as_ref().and_then(|d| d.model_id.clone());
                self.configured_default_effort = defaults.and_then(|d| d.effort);
                let target_harness = self.effective_default_harness_id(cx);
                if section == SettingsSection::Chats {
                    self.transcript_display = self.state.read(cx).transcript_display;
                }
                if section == SettingsSection::Harnesses {
                    self.harness_overrides = rt.harness_overrides();
                    self.custom_acp_agents = rt.custom_acp_agents();
                    self.harness_update_check =
                        rt.settings().harness_update_check().unwrap_or(true);
                    if let Ok(app) = rt.settings().ui_appearance() {
                        self.ui_appearance = app;
                    }
                }
                if (!self.harness_models_loaded
                    || self.harness_models_for != target_harness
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
                if !self.browser_data.history_loaded && !self.browser_data.history_loading {
                    self.refresh_browser_history(cx);
                }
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
            SettingsSection::Appearance => {
                let rt = self.state.read(cx).runtime.clone();
                if let Ok(app) = rt.settings().ui_appearance() {
                    crate::theme::sync_appearance_tokens(&app);
                    self.ui_appearance = app;
                }
                cx.notify();
            }
            SettingsSection::Editor | SettingsSection::Shortcuts | SettingsSection::Data => {
                cx.notify();
            }
        }
    }

    pub(super) fn sync_for_state_change(&mut self, cx: &mut Context<Self>) {
        let visible = is_settings_visible(self.state.read(cx));
        if !visible {
            self.was_visible = false;
            self.stop_resources_auto_poll();
            return;
        }
        let just_opened = !self.was_visible;
        self.was_visible = true;

        let (
            sec_rev,
            req_sec,
            req_browser_target,
            pinned_rev,
            voice_rev,
            editor_settings,
            transcript_display,
        ) = {
            let s = self.state.read(cx);
            (
                s.settings_section_rev,
                s.requested_settings_section,
                s.requested_browser_target,
                s.pinned_apps_rev,
                s.voice_state.status_rev,
                s.editor_settings.clone(),
                s.transcript_display,
            )
        };
        self.editor_settings = editor_settings;
        self.transcript_display = transcript_display;
        if sec_rev != self.last_settings_section_rev {
            self.last_settings_section_rev = sec_rev;
            if let Some(target) = req_sec {
                if target == SettingsSection::Browser {
                    self.apply_browser_settings_target(req_browser_target);
                }
                self.select_section(target, cx);
                return;
            }
        }
        if just_opened {
            if self.active_section == SettingsSection::Browser && req_browser_target.is_some() {
                self.apply_browser_settings_target(req_browser_target);
            }
            self.select_section(self.active_section, cx);
            return;
        }
        match self.active_section {
            SettingsSection::Harnesses | SettingsSection::Chats => {
                let (rt, sig) = {
                    let s = self.state.read(cx);
                    (s.runtime.clone(), harness_signature(&s.harnesses))
                };
                if self.harness_signature != sig {
                    self.rediscovering_harnesses = false;
                }
                let defaults = rt.settings().new_chat_defaults().ok();
                self.configured_default_harness_id =
                    defaults.as_ref().and_then(|d| d.harness_id.clone());
                self.configured_default_model_id =
                    defaults.as_ref().and_then(|d| d.model_id.clone());
                self.configured_default_effort = defaults.and_then(|d| d.effort);
                let target_harness = self.effective_default_harness_id(cx);
                if self.active_section == SettingsSection::Harnesses {
                    self.harness_overrides = rt.harness_overrides();
                    self.custom_acp_agents = rt.custom_acp_agents();
                }
                if (!self.harness_models_loaded
                    || self.harness_models_for != target_harness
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
        self.sync_resources_auto_poll(cx);
        cx.notify();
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
                let msg = format!("Failed to save update setting: {err}");
                toast(&self.state, msg, true, cx);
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
        toast(
            &self.state,
            "Refreshing harness discovery and caches…",
            false,
            cx,
        );
        self.sync_resources_auto_poll(cx);
        cx.notify();
    }

    pub(super) fn spawn_default_model_probe(
        &mut self,
        runtime: crate::runtime::BackendRuntime,
        harness_id: String,
        effort: Option<String>,
        seq: u64,
        cx: &mut Context<Self>,
    ) {
        let probe_rt = runtime.clone();
        let probe_hid = harness_id.clone();
        self.models_task = Some(cx.spawn(async move |this, cx| {
            let models = cx
                .background_executor()
                .spawn(async move { probe_rt.models_for_harness(&probe_hid) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.models_seq != seq {
                    return;
                }
                let saved = runtime.settings().new_chat_defaults().ok();
                let saved_valid = saved
                    .as_ref()
                    .filter(|d| d.harness_id.as_deref() == Some(harness_id.as_str()))
                    .and_then(|d| d.model_id.as_deref())
                    .filter(|mid| models.is_empty() || models.iter().any(|m| m.id == *mid))
                    .map(str::to_owned);
                let default_model = saved_valid
                    .or_else(|| ModelOption::launched(&models, None).map(|m| m.id.clone()));
                let cached = models.clone();
                this.harness_models = models;
                this.harness_models_loaded = true;
                this.harness_models_loading = false;
                this.configured_default_model_id = default_model.clone();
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
                    }
                    if saved.as_ref().and_then(|d| d.model_id.as_ref()).is_none() {
                        persist_model = default_model;
                    }
                    cx.notify();
                });
                if let Some(model_id) = persist_model
                    && let Err(err) = runtime.settings().set_new_chat_defaults(NewChatDefaults {
                        harness_id: Some(harness_id),
                        model_id: Some(model_id),
                        effort,
                    })
                {
                    let msg = format!("Failed to save default model: {err}");
                    toast(&this.state, msg, true, cx);
                }
                cx.notify();
            });
        }));
    }
}
