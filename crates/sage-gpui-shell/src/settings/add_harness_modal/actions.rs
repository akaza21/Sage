//! File picker, binary verification, harness override save, and custom ACP save actions
//! for `AddHarnessModal`.

use gpui::{Context, Entity, Window};
use gpui_component::input::InputState;
use sage_workbench_store::CustomAcpAgentDraft;

use super::AddHarnessModal;
use crate::settings::harness_actions::parse_multiline_args;
use sage_gpui_core::native_dialog::ask_for_path;
use sage_gpui_core::ui::toast;

impl AddHarnessModal {
    pub(super) fn clear_locate_verify(&mut self) {
        self.locate_verify_seq = self.locate_verify_seq.wrapping_add(1);
        self.locate_verifying = false;
        self.locate_verify_result = None;
        self.locate_task = None;
    }

    pub(super) fn select_locate_harness(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.locate_harness_id = Some(harness_id.clone());
        self.clear_locate_verify();
        let saved = self
            .state
            .read(cx)
            .runtime
            .harness_overrides()
            .into_iter()
            .find(|o| o.harness_id == harness_id)
            .and_then(|o| o.binary_path)
            .unwrap_or_default();
        self.locate_bin_input
            .update(cx, |inp, cx| inp.set_value(saved, window, cx));
        cx.notify();
    }

    pub(super) fn browse_executable(
        &mut self,
        input: Entity<InputState>,
        prompt: &'static str,
        reset_verify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = ask_for_path(false, prompt.into(), cx);
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Some(path)) = picked.await {
                let _ = view.update_in(cx, |this, window, cx| {
                    input.update(cx, |inp, cx| {
                        inp.set_value(path.display().to_string(), window, cx)
                    });
                    if reset_verify {
                        this.clear_locate_verify();
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn verify_locate_binary(&mut self, cx: &mut Context<Self>) {
        let raw = self.locate_bin_input.read(cx).value().trim().to_owned();
        if raw.is_empty() {
            self.locate_verify_result = Some(Err("Enter an absolute binary path first.".into()));
            cx.notify();
            return;
        }
        self.locate_verify_seq = self.locate_verify_seq.wrapping_add(1);
        let seq = self.locate_verify_seq;
        self.locate_verifying = true;
        self.locate_verify_result = None;
        let harness_id = self.locate_harness_id.clone();
        let runtime = self.state.read(cx).runtime.clone();
        cx.notify();
        self.locate_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(
                    async move { runtime.verify_harness_binary_path(&raw, harness_id.as_deref()) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.locate_verify_seq == seq {
                    this.locate_verifying = false;
                    this.locate_verify_result = Some(res.map_err(|e| e.public_message()));
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn save_locate_binary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hid) = self.locate_harness_id.clone() else {
            return;
        };
        let bin = self.locate_bin_input.read(cx).value().trim().to_owned();
        if bin.is_empty() {
            self.locate_verify_result =
                Some(Err("Choose or paste an executable path first.".into()));
            cx.notify();
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        let saved_cfg = runtime
            .harness_overrides()
            .into_iter()
            .find(|o| o.harness_id == hid)
            .and_then(|o| o.config_dir);
        match runtime.save_harness_override(&hid, Some(&bin), saved_cfg.as_deref()) {
            Ok(_) => {
                toast(
                    &self.state,
                    "Saved binary path; re-running discovery…",
                    false,
                    cx,
                );
                let close = self.on_close.clone();
                close(window, cx);
            }
            Err(err) => {
                self.locate_verify_result = Some(Err(err.to_string()));
                cx.notify();
            }
        }
    }

    pub(super) fn save_custom_acp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.custom_busy, true) {
            return;
        }
        let draft = CustomAcpAgentDraft {
            id: None,
            name: self.custom_name_input.read(cx).value().trim().to_owned(),
            executable: self.custom_exe_input.read(cx).value().trim().to_owned(),
            args: parse_multiline_args(&self.custom_args_input.read(cx).value()),
        };
        let runtime = self.state.read(cx).runtime.clone();
        let close = self.on_close.clone();
        cx.notify();
        self.custom_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { runtime.save_custom_acp_agent(draft) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.custom_busy = false;
                match res {
                    Ok(agents) => {
                        this.custom_acp_count = agents.len();
                        toast(&this.state, "Saved custom ACP agent.", false, cx);
                        close(window, cx);
                    }
                    Err(err) => {
                        toast(&this.state, format!("Custom ACP error: {err}"), true, cx);
                        cx.notify();
                    }
                }
            });
        }));
    }
}
