//! Persisted UI appearance mutations (curated themes, font size, density, chat layout,
//! reduced motion) and per-harness enable/disable toggles for `SettingsView`.

use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use gpui_component::input::InputState;
use sage_core::error::AppResult;
use sage_domain::chat::{
    AGENT_OVERVIEW_BOUNDS, AGENT_SIDEBAR_BOUNDS, EDITOR_PANEL_BOUNDS, EDITOR_TOOL_RAIL_BOUNDS,
};
use sage_workbench_store::{NewChatDefaults, SettingsStore, UiAppearance, UiTheme};

use super::SettingsView;
use super::actions::harness_signature;
use super::curated_themes::CuratedTheme;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{DarkThemePreset, apply_sage_theme_preset, sync_appearance_tokens};
use sage_gpui_core::ui::{apply_reduced_motion, toast};

impl SettingsView {
    pub(super) fn apply_curated_theme(
        &mut self,
        curated: CuratedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        save_curated_theme(&self.state, curated, &mut self.ui_appearance, window, cx);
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
        reset_device_name(&self.state, &self.device_name_input, window, cx);
    }

    pub(super) fn mutate_appearance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut UiAppearance),
    ) {
        let state = self.state.read(cx);
        let theme = (state.theme, state.dark_preset);
        let shown = &mut self.ui_appearance;
        save_appearance(&self.state, "appearance", theme, shown, window, cx, edit);
        cx.notify();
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
                let message = format!("Could not save {what}: {err}");
                toast(&self.state, message, true, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_harness_enabled(
        &mut self,
        harness_id: String,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let next_enabled = !self.ui_appearance.is_harness_enabled(&harness_id);
        let result = self.state.update(cx, |s, cx| {
            s.set_harness_enabled(&harness_id, next_enabled, cx)
        });
        let is_error = result.is_err();
        let message = match result {
            Ok(disabled) => {
                self.ui_appearance.disabled_harnesses = disabled;
                if next_enabled {
                    format!("{name} is in the agent menu again.")
                } else {
                    format!("{name} is hidden from the agent menu. Chats that use it keep it.")
                }
            }
            Err(err) => format!("Could not show or hide {name}: {err}"),
        };
        toast(&self.state, message, is_error, cx);
        cx.notify();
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

    pub(super) fn select_default_harness_preserving_scroll(
        &mut self,
        harness_id: String,
        ordered_available_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        let prev_id = self.effective_default_harness_id(cx);
        let prev_idx = prev_id
            .as_deref()
            .and_then(|id| ordered_available_ids.iter().position(|item| item == id));
        let next_idx = ordered_available_ids
            .iter()
            .position(|item| item == &harness_id);
        let panel_h = self
            .default_harness_panel_bounds
            .get()
            .map(|b| f32::from(b.size.height))
            .filter(|h| *h > 1.0)
            .unwrap_or(super::harness_inline::DEFAULT_INLINE_PANEL_HEIGHT_PX);
        let offset = self.section_scroll.offset();
        if !self.select_default_harness(harness_id, cx) {
            return;
        }
        let next_y = super::harness_inline::compensated_scroll_y_after_default_switch(
            f32::from(offset.y),
            prev_idx,
            next_idx,
            panel_h,
        );
        if (next_y - f32::from(offset.y)).abs() > 0.5 {
            self.section_scroll
                .set_offset(gpui::point(offset.x, gpui::px(next_y)));
        }
    }

    pub(super) fn select_default_harness(
        &mut self,
        harness_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let state = self.state.read(cx);
        let mut known = state.harnesses.iter();
        let install_state = known
            .find(|harness| harness.id == harness_id)
            .map_or("", |harness| harness.install_state.as_str());
        if matches!(install_state, "notInstalled" | "unavailable") {
            toast(
                &self.state,
                "Install or configure this harness before setting it as default.",
                true,
                cx,
            );
            return false;
        }
        let sig = harness_signature(&state.harnesses);
        let defaults = state.new_chat_defaults_for(&harness_id);
        let effort = defaults.effort.clone();
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        let saved = self.save_new_chat_defaults(defaults.clone(), "harness", cx);
        if saved {
            self.configured_default_harness_id = defaults.harness_id;
            self.configured_default_model_id = defaults.model_id;
            self.configured_default_effort = defaults.effort;
        }
        self.harness_models.clear();
        self.harness_models_for = Some(harness_id.clone());
        self.harness_signature = sig;
        self.harness_models_loaded = false;
        self.harness_models_loading = true;
        self.spawn_default_model_probe(harness_id, effort, seq, cx);
        saved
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
            let msg = format!("Could not save default {part}: {err}");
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

pub(super) fn save_curated_theme(
    state: &Entity<WorkbenchState>,
    curated: CuratedTheme,
    shown: &mut UiAppearance,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = (curated.ui_theme, curated.dark_preset);
    save_appearance(state, "theme", theme, shown, window, cx, |app| {
        app.theme = curated.ui_theme;
        app.dark_theme.preset = curated.dark_preset.as_preset_str().to_owned();
        app.dark_theme.accent = curated.dark_accent_hex.to_owned();
        app.light_theme.accent = curated.light_accent_hex.to_owned();
    });
}

fn save_appearance(
    state: &Entity<WorkbenchState>,
    what: &str,
    (theme, preset): (UiTheme, DarkThemePreset),
    shown: &mut UiAppearance,
    window: &mut Window,
    cx: &mut App,
    edit: impl FnOnce(&mut UiAppearance),
) {
    let settings = state.read(cx).runtime.settings();
    let mut next = settings.ui_appearance().unwrap_or_else(|_| shown.clone());
    edit(&mut next);
    let saved = match settings.set_ui_appearance(next) {
        Ok(saved) => saved,
        Err(err) => return toast(state, format!("Could not save {what}: {err}"), true, cx),
    };
    sync_appearance_tokens(&saved);
    apply_reduced_motion(saved.reduced_motion, cx);
    state.update(cx, |state, cx| {
        state.theme = theme;
        state.dark_preset = preset;
        cx.notify();
    });
    apply_sage_theme_preset(theme, preset, Some(window), cx);
    *shown = saved;
}

pub(super) fn reset_device_name(
    state: &Entity<WorkbenchState>,
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let detected = state.update(cx, |state, cx| {
        let is_reset = state.rename_local_device(None, cx);
        is_reset.then(|| state.local_device_name().to_owned())
    });
    if let Some(detected) = detected {
        input.update(cx, |input, cx| input.set_value(detected, window, cx));
    }
}
