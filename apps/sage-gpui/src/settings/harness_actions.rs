//! Harness override and custom ACP agent mutations for `SettingsView`.

use gpui::{Context, PathPromptOptions, Window};
use sage_workbench_store::CustomAcpAgentDraft;

use super::SettingsView;
use crate::ui::toast;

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
        if self.harness_draft_for.take().as_ref() != Some(&harness_id) {
            self.harness_bin_input
                .update(cx, |inp, cx| inp.set_value(bin, window, cx));
            self.harness_cfg_input
                .update(cx, |inp, cx| inp.set_value(cfg, window, cx));
        }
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
        let harness_id = self.expanded_harness_id.clone();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { runtime.verify_harness_binary_path(&raw, harness_id.as_deref()) },
                )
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

    pub(super) fn clear_harness_verify_state(&mut self) {
        self.verify_seq = self.verify_seq.wrapping_add(1);
        self.harness_verifying = false;
        self.harness_verify_result = None;
        self.harness_cfg_error = None;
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
            false,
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
            true,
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
        self.persist_harness_override(&harness_id, None, saved_cfg.as_deref(), false, cx);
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
        self.persist_harness_override(&harness_id, saved_bin.as_deref(), None, true, cx);
    }

    fn persist_harness_override(
        &mut self,
        harness_id: &str,
        binary_path: Option<&str>,
        config_dir: Option<&str>,
        is_config_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if is_config_dir {
            self.harness_cfg_error = None;
        } else {
            self.clear_harness_verify_state();
        }
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.save_harness_override(harness_id, binary_path, config_dir) {
            Ok(saved) => {
                self.harness_overrides = saved;
                toast(
                    &self.state,
                    "Saved harness override; re-running discovery…",
                    false,
                    cx,
                );
            }
            Err(err) => {
                if is_config_dir {
                    self.harness_cfg_error = Some(err.to_string());
                } else {
                    self.harness_verify_result = Some(Err(err.to_string()));
                }
                let msg = format!("Failed to save override: {err}");
                toast(&self.state, msg, true, cx);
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

    pub(super) fn open_new_custom_acp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.custom_acp_form_open = true;
        let draft_kept = std::mem::take(&mut self.custom_acp_draft_kept);
        if self.editing_custom_acp_id.take().is_none() && draft_kept {
            cx.notify();
            return;
        }
        self.custom_acp_name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.custom_acp_exe_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.custom_acp_args_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.custom_acp_env_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn edit_custom_acp_agent(
        &mut self,
        agent: sage_acp_core::CustomAcpAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.custom_acp_form_open = true;
        let draft_kept = std::mem::take(&mut self.custom_acp_draft_kept);
        if self.editing_custom_acp_id.replace(agent.id.clone()) == Some(agent.id) && draft_kept {
            cx.notify();
            return;
        }
        self.custom_acp_name_input
            .update(cx, |i, cx| i.set_value(agent.name, window, cx));
        self.custom_acp_exe_input
            .update(cx, |i, cx| i.set_value(agent.executable, window, cx));
        self.custom_acp_args_input.update(cx, |i, cx| {
            i.set_value(join_multiline_args(&agent.args), window, cx)
        });
        self.custom_acp_env_input
            .update(cx, |i, cx| i.set_value(agent.env.join(", "), window, cx));
        cx.notify();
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
        let args = parse_multiline_args(&self.custom_acp_args_input.read(cx).value());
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
            id: self.editing_custom_acp_id.clone(),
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
                        view.editing_custom_acp_id = None;
                        for inp in [
                            &view.custom_acp_name_input,
                            &view.custom_acp_exe_input,
                            &view.custom_acp_env_input,
                        ] {
                            inp.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                        view.custom_acp_args_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        toast(&view.state, "Saved custom ACP agent.", false, cx);
                    }
                    Err(err) => {
                        let msg = format!("Custom ACP agent error: {err}");
                        toast(&view.state, msg, true, cx);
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
                        toast(&view.state, "Removed custom ACP agent.", false, cx);
                    }
                    Err(err) => toast(&view.state, format!("Remove failed: {err}"), true, cx),
                }
                cx.notify();
            });
        });
        self.custom_acp_task = Some(task);
    }
}

pub fn parse_multiline_args(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn join_multiline_args(args: &[String]) -> String {
    args.join("\n")
}
