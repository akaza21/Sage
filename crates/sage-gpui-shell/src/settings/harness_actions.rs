//! Harness override and custom ACP agent mutations for `SettingsView`.

use gpui::{App, AppContext as _, Context, Entity, PathPromptOptions, Window};
use gpui_component::input::{InputContent, InputState};
use sage_acp_core::{CustomAcpAgent, validate_override_file};
use sage_core::error::AppResult;
use sage_workbench_store::CustomAcpAgentDraft;
use std::path::Path;

use super::SettingsView;
use super::harness_mcp::McpServers;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::ui::toast;

impl SettingsView {
    pub(super) fn load_harness_overrides(&mut self, rt: &BackendRuntime) {
        self.harness_overrides = rt.harness_overrides();
        self.unusable_harness_paths = self
            .harness_overrides
            .iter()
            .filter_map(|ov| ov.binary_path.clone())
            .filter(|path| validate_override_file(Path::new(path)).is_err())
            .collect();
    }

    pub(super) fn toggle_harness_config(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.expanded_harness_id.as_deref() == Some(harness_id.as_str()) {
            self.expanded_harness_id = None;
            self.harness_mcp = None;
            self.clear_harness_verify_state();
            cx.notify();
            return;
        }
        let rt = self.state.read(cx).runtime.clone();
        self.load_harness_overrides(&rt);
        let (bin, cfg) = self.saved_override(&harness_id);
        if self.harness_draft_for.take().as_ref() != Some(&harness_id) {
            set_text(&self.harness_bin_input, bin.unwrap_or_default(), window, cx);
            set_text(&self.harness_cfg_input, cfg.unwrap_or_default(), window, cx);
        }
        self.expanded_harness_id = Some(harness_id.clone());
        self.clear_harness_verify_state();
        self.load_harness_access(&harness_id, &rt);
        self.harness_mcp = Some(cx.new(|cx| McpServers::new(self.state.clone(), harness_id, cx)));
        cx.notify();
    }

    pub(super) fn saved_override(&self, harness_id: &str) -> (Option<String>, Option<String>) {
        (self.harness_overrides.iter())
            .find(|saved| saved.harness_id == harness_id)
            .map(|saved| (saved.binary_path.clone(), saved.config_dir.clone()))
            .unwrap_or_default()
    }

    pub(super) fn browse_harness_binary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.harness_bin_input.clone();
        let prompt = "Select harness executable";
        browse_into(
            input,
            true,
            prompt,
            window,
            cx,
            Self::clear_harness_verify_state,
        );
    }

    pub(super) fn choose_and_save_harness_binary(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select harness executable".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.first()
            {
                let chosen = path.display().to_string();
                let _ = view.update_in(cx, |view, window, cx| {
                    if view.expanded_harness_id.as_deref() == Some(harness_id.as_str()) {
                        set_text(&view.harness_bin_input, chosen.clone(), window, cx);
                    }
                    let (_, saved_cfg) = view.saved_override(&harness_id);
                    view.persist_harness_override(&harness_id, Some(chosen), saved_cfg, false, cx);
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
        let input = self.harness_cfg_input.clone();
        let prompt = "Select harness config directory";
        browse_into(input, false, prompt, window, cx, |_| {});
    }

    pub(super) fn verify_harness_binary(&mut self, cx: &mut Context<Self>) {
        let raw = typed(&self.harness_bin_input, cx);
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
        let harness_id = self.expanded_harness_id.clone();
        self.verify_task = self.in_background(
            cx,
            move |runtime| {
                runtime
                    .verify_harness_binary_path(&raw, harness_id.as_deref())
                    .map_err(|err| err.public_message())
            },
            move |view, result, _| {
                if view.verify_seq == seq {
                    view.harness_verifying = false;
                    view.harness_verify_result = Some(result);
                }
            },
        );
    }

    pub(super) fn clear_harness_verify_state(&mut self) {
        self.verify_seq = self.verify_seq.wrapping_add(1);
        self.harness_verifying = false;
        self.harness_verify_result = None;
        self.harness_cfg_error = None;
        self.verify_task = None;
    }

    pub(super) fn save_harness_binary(&mut self, harness_id: &str, cx: &mut Context<Self>) {
        let bin = typed(&self.harness_bin_input, cx);
        let (_, saved_cfg) = self.saved_override(harness_id);
        self.persist_harness_override(
            harness_id,
            (!bin.is_empty()).then_some(bin),
            saved_cfg,
            false,
            cx,
        );
    }

    pub(super) fn save_harness_config_dir(&mut self, harness_id: &str, cx: &mut Context<Self>) {
        let cfg = typed(&self.harness_cfg_input, cx);
        let (saved_bin, _) = self.saved_override(harness_id);
        self.persist_harness_override(
            harness_id,
            saved_bin,
            (!cfg.is_empty()).then_some(cfg),
            true,
            cx,
        );
    }

    pub(super) fn reset_harness_binary(
        &mut self,
        harness_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        set_text(&self.harness_bin_input, "", window, cx);
        self.save_harness_binary(harness_id, cx);
    }

    pub(super) fn reset_harness_config_dir(
        &mut self,
        harness_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        set_text(&self.harness_cfg_input, "", window, cx);
        self.save_harness_config_dir(harness_id, cx);
    }

    fn persist_harness_override(
        &mut self,
        harness_id: &str,
        binary_path: Option<String>,
        config_dir: Option<String>,
        is_config_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if is_config_dir {
            self.harness_cfg_error = None;
        } else {
            self.clear_harness_verify_state();
        }
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.save_harness_override(
            harness_id,
            binary_path.as_deref(),
            config_dir.as_deref(),
        ) {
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
                let msg = format!("Could not save override: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn browse_custom_acp_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.custom_acp_exe_input.clone();
        let prompt = "Select custom ACP agent executable";
        browse_into(input, true, prompt, window, cx, |_| {});
    }

    pub(super) fn open_new_custom_acp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.custom_acp_form_open = true;
        let draft_kept = std::mem::take(&mut self.custom_acp_draft_kept);
        if self.editing_custom_acp_id.take().is_none() && draft_kept {
            cx.notify();
            return;
        }
        self.fill_custom_acp_form("", "", "", window, cx);
        cx.notify();
    }

    pub(super) fn edit_custom_acp_agent(
        &mut self,
        agent: CustomAcpAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.custom_acp_form_open = true;
        let draft_kept = std::mem::take(&mut self.custom_acp_draft_kept);
        if self.editing_custom_acp_id.replace(agent.id.clone()) == Some(agent.id) && draft_kept {
            cx.notify();
            return;
        }
        let args = join_multiline_args(&agent.args);
        self.fill_custom_acp_form(&agent.name, &agent.executable, &args, window, cx);
        cx.notify();
    }

    fn fill_custom_acp_form(
        &self,
        name: &str,
        executable: &str,
        args: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        set_text(&self.custom_acp_name_input, name.to_owned(), window, cx);
        set_text(
            &self.custom_acp_exe_input,
            executable.to_owned(),
            window,
            cx,
        );
        self.custom_acp_args_input.update(cx, |input, cx| {
            input.set_value(args.to_owned(), window, cx);
        });
    }

    pub(super) fn save_custom_acp_agent(&mut self, cx: &mut Context<Self>) {
        let draft = CustomAcpAgentDraft {
            id: self.editing_custom_acp_id.clone(),
            name: typed(&self.custom_acp_name_input, cx),
            executable: typed(&self.custom_acp_exe_input, cx),
            args: parse_multiline_args(&self.custom_acp_args_input.read(cx).value()),
        };
        self.change_custom_acp_agents(
            move |runtime| runtime.save_custom_acp_agent(draft),
            "Saved custom ACP agent.",
            "Custom ACP agent error",
            |view| {
                view.custom_acp_form_open = false;
                view.editing_custom_acp_id = None;
            },
            cx,
        );
    }

    pub(super) fn remove_custom_acp_agent(&mut self, id: String, cx: &mut Context<Self>) {
        self.change_custom_acp_agents(
            move |runtime| runtime.remove_custom_acp_agent(&id),
            "Removed custom ACP agent.",
            "Remove failed",
            |_| {},
            cx,
        );
    }

    fn change_custom_acp_agents(
        &mut self,
        work: impl FnOnce(BackendRuntime) -> AppResult<Vec<CustomAcpAgent>> + Send + 'static,
        done: &'static str,
        failed: &'static str,
        on_changed: fn(&mut Self),
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.custom_acp_busy, true) {
            return;
        }
        self.custom_acp_task = self.in_background(cx, work, move |view, result, cx| {
            view.custom_acp_busy = false;
            match result {
                Ok(agents) => {
                    view.custom_acp_agents = agents;
                    on_changed(view);
                    toast(&view.state, done, false, cx);
                }
                Err(err) => toast(&view.state, format!("{failed}: {err}"), true, cx),
            }
        });
    }
}

fn typed(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}

fn set_text(
    input: &Entity<InputState>,
    text: impl Into<InputContent>,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    input.update(cx, |input, cx| input.set_value(text, window, cx));
}

fn browse_into(
    input: Entity<InputState>,
    files: bool,
    prompt: &'static str,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    on_picked: fn(&mut SettingsView),
) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files,
        directories: !files,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    cx.spawn_in(window, async move |view, cx| {
        if let Ok(Ok(Some(paths))) = picked.await
            && let Some(path) = paths.first()
        {
            let _ = view.update_in(cx, |view, window, cx| {
                set_text(&input, path.display().to_string(), window, cx);
                on_picked(view);
                cx.notify();
            });
        }
    })
    .detach();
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
