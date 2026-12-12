//! Harness override, custom ACP agent, Editor, Chats, and Data mutations for `SettingsView`.

use std::collections::BTreeMap;

use gpui::{Context, PathPromptOptions, Window};
use sage_domain::chat::{AGENT_SIDEBAR_BOUNDS, EDITOR_TOOL_RAIL_BOUNDS, WorkbenchWindowMode};
use sage_workbench_store::CustomAcpAgentDraft;
use serde_json::json;

use super::SettingsView;

impl SettingsView {
    pub(super) fn toggle_harness_config(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.expanded_harness_id.as_deref() == Some(harness_id.as_str()) {
            self.expanded_harness_id = None;
            self.clear_harness_verify_state();
            cx.notify();
            return;
        }
        let rt = self.state.read(cx).runtime.clone();
        self.harness_overrides = rt.harness_overrides();
        let (bin, cfg) = self
            .harness_overrides
            .iter()
            .find(|ov| ov.harness_id == harness_id)
            .map(|ov| {
                (
                    ov.binary_path.clone().unwrap_or_default(),
                    ov.config_dir.clone().unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        self.harness_bin_input
            .update(cx, |inp, cx| inp.set_value(bin, window, cx));
        self.harness_cfg_input
            .update(cx, |inp, cx| inp.set_value(cfg, window, cx));
        self.expanded_harness_id = Some(harness_id);
        self.clear_harness_verify_state();
        cx.notify();
    }

    pub(super) fn browse_harness_binary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select harness executable".into()),
        });
        let input = self.harness_bin_input.clone();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(first) = paths.into_iter().next()
            {
                let path_str = first.display().to_string();
                let _ = cx.update(|win, cx| {
                    input.update(cx, |inp, cx| inp.set_value(path_str, win, cx));
                });
                let _ = this.update(cx, |view, cx| {
                    view.clear_harness_verify_state();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn browse_harness_config_dir(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select harness config directory".into()),
        });
        let input = self.harness_cfg_input.clone();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(first) = paths.into_iter().next()
            {
                let path_str = first.display().to_string();
                let _ = cx.update(|win, cx| {
                    input.update(cx, |inp, cx| inp.set_value(path_str, win, cx));
                });
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    pub(super) fn verify_harness_binary(&mut self, cx: &mut Context<Self>) {
        let raw = self.harness_bin_input.read(cx).value().trim().to_owned();
        if raw.is_empty() {
            self.harness_verify_result = Some(Err(
                "Enter an absolute path to a harness executable first.".into(),
            ));
            cx.notify();
            return;
        }
        self.verify_seq = self.verify_seq.wrapping_add(1);
        let seq = self.verify_seq;
        self.harness_verifying = true;
        self.harness_verify_result = None;
        let runtime = self.state.read(cx).runtime.clone();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.verify_harness_binary_path(&raw) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.verify_seq != seq {
                    return;
                }
                view.harness_verifying = false;
                view.harness_verify_result = Some(result);
                cx.notify();
            });
        });
        self.verify_task = Some(task);
    }

    fn clear_harness_verify_state(&mut self) {
        self.verify_seq = self.verify_seq.wrapping_add(1);
        self.harness_verifying = false;
        self.harness_verify_result = None;
        self.verify_task = None;
    }

    pub(super) fn save_harness_binary(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let bin = self.harness_bin_input.read(cx).value().trim().to_owned();
        let saved_cfg = self
            .harness_overrides
            .iter()
            .find(|ov| ov.harness_id == harness_id)
            .and_then(|ov| ov.config_dir.clone());
        self.persist_harness_override(
            &harness_id,
            (!bin.is_empty()).then_some(bin.as_str()),
            saved_cfg.as_deref(),
            cx,
        );
    }

    pub(super) fn save_harness_config_dir(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let cfg = self.harness_cfg_input.read(cx).value().trim().to_owned();
        let saved_bin = self
            .harness_overrides
            .iter()
            .find(|ov| ov.harness_id == harness_id)
            .and_then(|ov| ov.binary_path.clone());
        self.persist_harness_override(
            &harness_id,
            saved_bin.as_deref(),
            (!cfg.is_empty()).then_some(cfg.as_str()),
            cx,
        );
    }

    pub(super) fn reset_harness_binary(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.harness_bin_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        let saved_cfg = self
            .harness_overrides
            .iter()
            .find(|ov| ov.harness_id == harness_id)
            .and_then(|ov| ov.config_dir.clone());
        self.persist_harness_override(&harness_id, None, saved_cfg.as_deref(), cx);
    }

    pub(super) fn reset_harness_config_dir(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.harness_cfg_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        let saved_bin = self
            .harness_overrides
            .iter()
            .find(|ov| ov.harness_id == harness_id)
            .and_then(|ov| ov.binary_path.clone());
        self.persist_harness_override(&harness_id, saved_bin.as_deref(), None, cx);
    }

    fn persist_harness_override(
        &mut self,
        harness_id: &str,
        binary_path: Option<&str>,
        config_dir: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.clear_harness_verify_state();
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.save_harness_override(harness_id, binary_path, config_dir) {
            Ok(saved) => {
                self.harness_overrides = saved;
                self.push_pw_toast("Saved harness override; re-running discovery…", false, cx);
            }
            Err(err) => {
                self.harness_verify_result = Some(Err(err.to_string()));
                self.push_pw_toast(format!("Failed to save override: {err}"), true, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn browse_custom_acp_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select custom ACP agent executable".into()),
        });
        let input = self.custom_acp_exe_input.clone();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(first) = paths.into_iter().next()
            {
                let path_str = first.display().to_string();
                let _ = cx.update(|win, cx| {
                    input.update(cx, |inp, cx| inp.set_value(path_str, win, cx));
                });
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    pub(super) fn save_custom_acp_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.custom_acp_busy {
            return;
        }
        let name = self
            .custom_acp_name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let executable = self.custom_acp_exe_input.read(cx).value().trim().to_owned();
        let args: Vec<String> = self
            .custom_acp_args_input
            .read(cx)
            .value()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let env: Vec<String> = self
            .custom_acp_env_input
            .read(cx)
            .value()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let runtime = self.state.read(cx).runtime.clone();
        let draft = CustomAcpAgentDraft {
            id: None,
            name,
            executable,
            args,
            env,
        };
        self.custom_acp_busy = true;
        cx.notify();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.save_custom_acp_agent(draft) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.custom_acp_busy = false;
                view.custom_acp_task = None;
                match result {
                    Ok(agents) => {
                        view.custom_acp_agents = agents;
                        view.custom_acp_form_open = false;
                        for inp in [
                            &view.custom_acp_name_input,
                            &view.custom_acp_exe_input,
                            &view.custom_acp_args_input,
                            &view.custom_acp_env_input,
                        ] {
                            inp.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                        view.push_pw_toast("Saved custom ACP agent.", false, cx);
                    }
                    Err(err) => {
                        view.push_pw_toast(format!("Custom ACP agent error: {err}"), true, cx);
                    }
                }
                cx.notify();
            });
        });
        self.custom_acp_task = Some(task);
    }

    pub(super) fn remove_custom_acp_agent(&mut self, id: String, cx: &mut Context<Self>) {
        if self.custom_acp_busy {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        self.custom_acp_busy = true;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.remove_custom_acp_agent(&id) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.custom_acp_busy = false;
                view.custom_acp_task = None;
                match result {
                    Ok(agents) => {
                        view.custom_acp_agents = agents;
                        view.push_pw_toast("Removed custom ACP agent.", false, cx);
                    }
                    Err(err) => view.push_pw_toast(format!("Remove failed: {err}"), true, cx),
                }
                cx.notify();
            });
        });
        self.custom_acp_task = Some(task);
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
            Err(err) => self.push_pw_toast(format!("Editor setting failed: {err}"), true, cx),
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
            Err(err) => {
                self.push_pw_toast(format!("Failed to save title setting: {err}"), true, cx)
            }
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
        self.push_pw_toast("Workbench layout reset to defaults.", false, cx);
    }
}
