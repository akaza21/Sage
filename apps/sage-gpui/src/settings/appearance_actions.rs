//! Persisted UI appearance mutations (curated themes, font size, density, chat layout,
//! reduced motion), editor patches, and per-harness enable/disable toggles for `SettingsView`.

use std::collections::BTreeMap;

use gpui::{Context, Window};
use sage_domain::chat::{AGENT_SIDEBAR_BOUNDS, EDITOR_TOOL_RAIL_BOUNDS, WorkbenchWindowMode};
use sage_workbench_store::{ConversationWidth, NewChatDefaults, UiAppearance, UiDensity};
use serde_json::json;

use super::SettingsView;
use super::actions::harness_signature;
use super::curated_themes::CuratedTheme;
use crate::theme::{apply_sage_theme_preset, sync_appearance_tokens};
use crate::ui::{apply_reduced_motion, toast};

impl SettingsView {
    pub(super) fn apply_curated_theme(
        &mut self,
        curated: CuratedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let mut next = runtime
            .settings()
            .ui_appearance()
            .unwrap_or_else(|_| self.ui_appearance.clone());
        next.theme = curated.ui_theme;
        next.dark_theme.preset = curated.dark_preset.as_preset_str().to_owned();
        next.dark_theme.accent = curated.dark_accent_hex.to_owned();
        next.light_theme.accent = curated.light_accent_hex.to_owned();
        match runtime.settings().set_ui_appearance(next) {
            Ok(saved) => {
                sync_appearance_tokens(&saved);
                self.ui_appearance = saved;
                self.state.update(cx, |s, cx| {
                    s.theme = curated.ui_theme;
                    s.dark_preset = curated.dark_preset;
                    apply_sage_theme_preset(
                        curated.ui_theme,
                        curated.dark_preset,
                        Some(window),
                        cx,
                    );
                    cx.notify();
                });
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save theme: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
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
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut UiAppearance),
    ) {
        let (runtime, theme, preset) = {
            let s = self.state.read(cx);
            (s.runtime.clone(), s.theme, s.dark_preset)
        };
        let mut next = runtime
            .settings()
            .ui_appearance()
            .unwrap_or_else(|_| self.ui_appearance.clone());
        edit(&mut next);
        match runtime.settings().set_ui_appearance(next) {
            Ok(saved) => {
                sync_appearance_tokens(&saved);
                apply_reduced_motion(saved.reduced_motion, cx);
                self.ui_appearance = saved;
                apply_sage_theme_preset(theme, preset, window, cx);
                self.state.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save appearance: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
    }

    pub(super) fn set_ui_font_size(
        &mut self,
        size: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mutate_appearance(Some(window), cx, |app| {
            app.font_size = size;
        });
    }

    pub(super) fn set_ui_density(
        &mut self,
        density: UiDensity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mutate_appearance(Some(window), cx, |app| {
            app.density = density;
        });
    }

    pub(super) fn set_conversation_width(
        &mut self,
        width: ConversationWidth,
        cx: &mut Context<Self>,
    ) {
        self.mutate_appearance(None, cx, |app| {
            app.conversation_width = width;
        });
    }

    pub(super) fn set_show_context_usage(&mut self, show: bool, cx: &mut Context<Self>) {
        self.mutate_appearance(None, cx, |app| {
            app.show_context_usage = show;
        });
    }

    pub(super) fn set_reduced_motion(&mut self, reduced: bool, cx: &mut Context<Self>) {
        self.mutate_appearance(None, cx, |app| {
            app.reduced_motion = reduced;
        });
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

    pub(super) fn set_editor_int(&mut self, key: &str, value: i64, cx: &mut Context<Self>) {
        let mut patch = BTreeMap::new();
        patch.insert(key.to_owned(), json!(value));
        self.apply_editor_patch(patch, cx);
    }

    pub(super) fn set_editor_bool(&mut self, key: &str, value: bool, cx: &mut Context<Self>) {
        let mut patch = BTreeMap::new();
        patch.insert(key.to_owned(), json!(value));
        self.apply_editor_patch(patch, cx);
    }

    pub(super) fn set_editor_text(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        let mut patch = BTreeMap::new();
        patch.insert(key.to_owned(), json!(value));
        self.apply_editor_patch(patch, cx);
    }

    fn apply_editor_patch(
        &mut self,
        patch: BTreeMap<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_editor_settings(&patch) {
            Ok(updated) => {
                self.editor_settings = updated.clone();
                self.state.update(cx, |s, cx| {
                    s.editor_settings = updated;
                    s.editor_settings_revision = s.editor_settings_revision.wrapping_add(1);
                    cx.notify();
                });
                cx.notify();
            }
            Err(err) => toast(
                &self.state,
                format!("Editor setting failed: {err}"),
                true,
                cx,
            ),
        }
    }

    pub(super) fn set_title_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut next = self.title_prefs.clone();
        next.enabled = enabled;
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_title_preferences(next) {
            Ok(saved) => {
                self.title_prefs = saved;
                cx.notify();
            }
            Err(err) => toast(
                &self.state,
                format!("Failed to save title setting: {err}"),
                true,
                cx,
            ),
        }
    }

    pub(super) fn reset_workbench_layout(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.agent_sidebar_width = f32::from(AGENT_SIDEBAR_BOUNDS.1);
            s.editor_tool_rail_width = f32::from(EDITOR_TOOL_RAIL_BOUNDS.1);
            s.agent_right_pane_width = None;
            s.set_right_pane(false, false, cx);
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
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
        let (runtime, sig, state_str, effort, known_models, active_model_for_target) = {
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
                s.selected_effort.clone(),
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
            effort.as_deref(),
        );
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        let save_res = runtime.settings().set_new_chat_defaults(NewChatDefaults {
            harness_id: Some(harness_id.clone()),
            model_id: preserved_model.clone(),
            effort: preserved_effort.clone(),
        });
        if save_res.is_ok() {
            self.configured_default_harness_id = Some(harness_id.clone());
            self.configured_default_model_id = preserved_model.clone();
            self.configured_default_effort = preserved_effort.clone();
        }
        self.harness_models.clear();
        self.harness_models_for = Some(harness_id.clone());
        self.harness_signature = sig;
        self.harness_models_loaded = false;
        self.harness_models_loading = true;
        let target_model = preserved_model.clone();
        let target_effort = preserved_effort.clone();
        self.state.update(cx, |s, cx| {
            let chat_key = s.active_chat_key();
            s.select_harness_for_chat_notifying(&chat_key, harness_id.clone(), cx);
            if let Some(mid) = target_model {
                s.select_model_for_chat(&chat_key, mid, cx);
            }
            if target_effort.is_some() {
                s.select_effort_for_chat(&chat_key, target_effort, cx);
            }
            if let Err(err) = save_res {
                s.push_toast(format!("Failed to save default harness: {err}"), true);
            }
            cx.notify();
        });
        cx.notify();
        self.spawn_default_model_probe(runtime, harness_id, preserved_effort, seq, cx);
    }

    pub(super) fn select_default_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let hid = self.effective_default_harness_id(cx);
        let rt = self.state.read(cx).runtime.clone();
        let effort = self.configured_default_effort.clone();
        self.configured_default_model_id = Some(model_id.clone());
        self.state.update(cx, |s, cx| {
            if s.selected_harness_id == hid {
                let key = s.active_chat_key();
                s.select_model_for_chat(&key, model_id.clone(), cx);
            }
        });
        if let Some(harness_id) = hid
            && let Err(err) = rt.settings().set_new_chat_defaults(NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: Some(model_id),
                effort,
            })
        {
            let msg = format!("Failed to save default model: {err}");
            toast(&self.state, msg, true, cx);
        }
        cx.notify();
    }

    pub(super) fn select_default_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        let hid = self.effective_default_harness_id(cx);
        let rt = self.state.read(cx).runtime.clone();
        let mid = self.configured_default_model_id.clone();
        self.configured_default_effort = effort.clone();
        self.state.update(cx, |s, cx| {
            if s.selected_harness_id == hid {
                let key = s.active_chat_key();
                s.select_effort_for_chat(&key, effort.clone(), cx);
            }
        });
        if let Some(harness_id) = hid
            && let Err(err) = rt.settings().set_new_chat_defaults(NewChatDefaults {
                harness_id: Some(harness_id),
                model_id: mid,
                effort,
            })
        {
            let msg = format!("Failed to save default effort: {err}");
            toast(&self.state, msg, true, cx);
        }
        cx.notify();
    }
}
