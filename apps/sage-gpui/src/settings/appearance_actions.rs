//! Persisted UI appearance mutations (curated themes, font size, density, chat layout,
//! reduced motion) and per-harness enable/disable toggles for `SettingsView`.

use gpui::{App, AppContext as _, Context, Task, Window};
use sage_core::error::AppResult;
use sage_domain::chat::{
    AGENT_OVERVIEW_BOUNDS, AGENT_SIDEBAR_BOUNDS, EDITOR_PANEL_BOUNDS, EDITOR_TOOL_RAIL_BOUNDS,
};
use sage_workbench_store::{NewChatDefaults, SettingsStore, UiAppearance, UiTheme};

use super::SettingsView;
use super::actions::harness_signature;
use super::curated_themes::CuratedTheme;
use crate::runtime::BackendRuntime;
use crate::theme::{DarkThemePreset, apply_sage_theme_preset, sync_appearance_tokens};
use crate::ui::{apply_reduced_motion, toast};

impl SettingsView {
    pub(super) fn apply_curated_theme(
        &mut self,
        curated: CuratedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = |app: &mut UiAppearance| {
            app.theme = curated.ui_theme;
            app.dark_theme.preset = curated.dark_preset.as_preset_str().to_owned();
            app.dark_theme.accent = curated.dark_accent_hex.to_owned();
            app.light_theme.accent = curated.light_accent_hex.to_owned();
        };
        let theme = (curated.ui_theme, curated.dark_preset);
        self.save_appearance("theme", theme, window, cx, edit);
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

    pub(super) fn mutate_appearance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut UiAppearance),
    ) {
        let state = self.state.read(cx);
        let theme = (state.theme, state.dark_preset);
        self.save_appearance("appearance", theme, window, cx, edit);
    }

    fn save_appearance(
        &mut self,
        what: &str,
        (theme, preset): (UiTheme, DarkThemePreset),
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut UiAppearance),
    ) {
        let mut next =
            (self.settings(cx).ui_appearance()).unwrap_or_else(|_| self.ui_appearance.clone());
        edit(&mut next);
        let saved = self.settings(cx).set_ui_appearance(next);
        self.keep_saved(what, saved, cx, |this, saved, cx| {
            sync_appearance_tokens(&saved);
            apply_reduced_motion(saved.reduced_motion, cx);
            this.ui_appearance = saved;
            this.state.update(cx, |s, cx| {
                s.theme = theme;
                s.dark_preset = preset;
                cx.notify();
            });
            apply_sage_theme_preset(theme, preset, Some(window), cx);
        });
    }

    pub(super) fn settings<'a>(&self, cx: &'a App) -> &'a SettingsStore {
        self.state.read(cx).runtime.settings()
    }

    pub(super) fn in_background<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce(BackendRuntime) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Option<Task<()>> {
        let runtime = self.state.read(cx).runtime.clone();
        cx.notify();
        Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work(runtime) }).await;
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        }))
    }

    pub(super) fn keep_saved<T>(
        &mut self,
        what: &str,
        saved: AppResult<T>,
        cx: &mut Context<Self>,
        keep: impl FnOnce(&mut Self, T, &mut Context<Self>),
    ) {
        match saved {
            Ok(saved) => keep(self, saved, cx),
            Err(err) => {
                let message = format!("Failed to save {what}: {err}");
                toast(&self.state, message, true, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_harness_enabled(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let currently_enabled = self.ui_appearance.is_harness_enabled(&harness_id);
        let next_enabled = !currently_enabled;
        let result = self.state.update(cx, |s, cx| {
            s.set_harness_enabled(&harness_id, next_enabled, cx)
        });
        match result {
            Ok(disabled) => {
                self.ui_appearance.disabled_harnesses = disabled;
                let msg = if next_enabled {
                    format!("Enabled {harness_id} for chats.")
                } else {
                    format!("Hidden {harness_id} from quick selector.")
                };
                toast(&self.state, msg, false, cx);
                cx.notify();
            }
            Err(err) => {
                toast(
                    &self.state,
                    format!("Failed to update harness visibility: {err}"),
                    true,
                    cx,
                );
            }
        }
    }

    pub(super) fn reset_workbench_layout(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.agent_sidebar_width = f32::from(AGENT_SIDEBAR_BOUNDS.1);
            s.editor_tool_rail_width = f32::from(EDITOR_TOOL_RAIL_BOUNDS.1);
            s.editor_panel_height = f32::from(EDITOR_PANEL_BOUNDS.1);
            s.agent_right_pane_width = None;
            s.agent_overview_percent = f32::from(AGENT_OVERVIEW_BOUNDS.1);
            s.set_right_pane(false, false, cx);
            s.persist_layout();
            cx.notify();
        });
        toast(
            &self.state,
            "Workbench layout reset to defaults.",
            false,
            cx,
        );
    }

    pub(super) fn select_default_harness(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let (runtime, sig, state_str, known_models, active_model_for_target) = {
            let s = self.state.read(cx);
            let h_state = s
                .harnesses
                .iter()
                .find(|h| h.id == harness_id)
                .map(|h| h.install_state.clone())
                .unwrap_or_default();
            let cached = s.cached_models_for_harness(&harness_id);
            let models = if !cached.is_empty() {
                cached.to_vec()
            } else {
                s.runtime.known_models_for_harness(&harness_id)
            };
            let active_model = (s.selected_harness_id.as_deref() == Some(harness_id.as_str()))
                .then(|| s.selected_model_id.clone())
                .flatten();
            (
                s.runtime.clone(),
                harness_signature(&s.harnesses),
                h_state,
                models,
                active_model,
            )
        };
        if matches!(state_str.as_str(), "notInstalled" | "unavailable") {
            toast(
                &self.state,
                "Install or configure this harness before setting it as default.",
                true,
                cx,
            );
            return;
        }
        let existing_defaults = runtime.settings().new_chat_defaults().ok();
        let (preserved_model, preserved_effort) = crate::state::resolve_default_model_for_harness(
            existing_defaults.as_ref(),
            &harness_id,
            &known_models,
            active_model_for_target.as_deref(),
        );
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        let defaults = NewChatDefaults {
            harness_id: Some(harness_id.clone()),
            model_id: preserved_model.clone(),
            effort: preserved_effort.clone(),
        };
        if self.save_new_chat_defaults(defaults, "harness", cx) {
            self.configured_default_harness_id = Some(harness_id.clone());
            self.configured_default_model_id = preserved_model;
            self.configured_default_effort = preserved_effort.clone();
        }
        self.harness_models.clear();
        self.harness_models_for = Some(harness_id.clone());
        self.harness_signature = sig;
        self.harness_models_loaded = false;
        self.harness_models_loading = true;
        self.spawn_default_model_probe(harness_id, preserved_effort, seq, cx);
    }

    pub(super) fn save_new_chat_defaults(
        &self,
        defaults: NewChatDefaults,
        part: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let saved = self
            .state
            .update(cx, |s, cx| s.change_new_chat_defaults(defaults, cx));
        if let Err(err) = &saved {
            let msg = format!("Failed to save default {part}: {err}");
            toast(&self.state, msg, true, cx);
        }
        saved.is_ok()
    }

    pub(super) fn select_default_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        self.configured_default_model_id = Some(model_id.clone());
        if let Some(harness_id) = self.effective_default_harness_id(cx) {
            let defaults = NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: Some(model_id),
                effort: self.configured_default_effort.clone(),
            };
            self.save_new_chat_defaults(defaults, "model", cx);
        }
        cx.notify();
    }

    pub(super) fn select_default_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        self.configured_default_effort = effort.clone();
        if let Some(harness_id) = self.effective_default_harness_id(cx) {
            let defaults = NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: self.configured_default_model_id.clone(),
                effort,
            };
            self.save_new_chat_defaults(defaults, "effort", cx);
        }
        cx.notify();
    }
}
