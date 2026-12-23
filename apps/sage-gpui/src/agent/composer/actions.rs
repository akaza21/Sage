//! Draft submission, attachment loading, slash-command routing, and cancel actions for `ComposerView`.

use std::path::PathBuf;

use gpui::{App, Context, Focusable as _, Window};

use super::attachment_io::read_bounded_attachment;
use super::attachments::{attachment_from_clipboard_image, prompt_and_load_attachment};
use super::dispatch::{execute_send_or_queue, execute_slash_action};
use super::inline_popovers::SlashAction;
use super::queued::replace_mention_in_draft;
use super::target::slot_project;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::agent::{resolve_slot_chat_id, slot_chat_key};
use crate::native_dialog::{FileFilter, pick_single_file};
use crate::shell::DismissOverlay;
use crate::state::MAX_ATTACHMENTS;
use crate::ui::toast;
use sage_workbench_store::ProjectRegistryStore as _;

impl ComposerView {
    pub(super) fn toggle_plan_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plan_mode = !self.plan_mode;
        let on = self.plan_mode;
        let slot = self.slot;
        self.state.update(cx, |s, cx| {
            let key = slot_chat_key(s, slot);
            s.set_plan_mode(&key, on);
            cx.notify();
        });
        self.close_popover(window, cx);
    }

    pub(super) fn pick_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover(window, cx);
        let (chat_key, attach_id, initial_dir) = self.state.update(cx, |s, _| {
            let key = slot_chat_key(s, self.slot);
            let dir = slot_project(s, self.slot)
                .and_then(|project| s.runtime.database().root_records(&project.id).ok())
                .and_then(|roots| roots.into_iter().next())
                .map(|r| r.absolute_path);
            (key, s.next_attachment_id(), dir)
        });
        prompt_and_load_attachment(
            self.state.clone(),
            chat_key,
            attach_id,
            initial_dir,
            window,
            cx,
        );
    }

    pub(super) fn locate_harness_binary(
        &mut self,
        harness_id: String,
        harness_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popover_silent(cx);
        let st = self.state.clone();
        let filters = vec![
            FileFilter {
                label: "Executables (*.exe, *.cmd, *.bat)",
                pattern: "*.exe;*.cmd;*.bat;*.com",
            },
            FileFilter {
                label: "All files (*.*)",
                pattern: "*.*",
            },
        ];
        pick_single_file(
            window,
            format!("Locate {harness_name} executable"),
            None,
            filters,
            move |path, cx| {
                let path_str = path.display().to_string();
                let runtime = st.read(cx).runtime.clone();
                let existing_cfg = runtime
                    .harness_overrides()
                    .into_iter()
                    .find(|ov| ov.harness_id == harness_id)
                    .and_then(|ov| ov.config_dir);
                let hid = harness_id.clone();
                let hname = harness_name.clone();
                let st_done = st.clone();
                let toast_id = st.update(cx, |s, cx| {
                    s.push_progress_toast(format!("Verifying {hname} binary…"), cx)
                });
                cx.spawn(async move |cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            runtime.save_harness_override(
                                &hid,
                                Some(&path_str),
                                existing_cfg.as_deref(),
                            )
                        })
                        .await;
                    cx.update(|cx| {
                        st_done.update(cx, |s, cx| match res {
                            Ok(_) => {
                                s.reload_bootstrap();
                                s.request_harness_models_async(harness_id.clone(), cx);
                                s.finish_progress_toast(
                                    toast_id,
                                    format!("Saved {hname} binary path; harnesses refreshed."),
                                    false,
                                    cx,
                                );
                            }
                            Err(err) => {
                                s.finish_progress_toast(
                                    toast_id,
                                    format!("Could not verify {hname} binary: {err}"),
                                    true,
                                    cx,
                                );
                            }
                        });
                    });
                })
                .detach();
            },
            cx,
        );
    }

    pub(super) fn attach_clipboard_image(
        &mut self,
        clip_img: gpui::Image,
        cx: &mut Context<Self>,
    ) -> bool {
        let (chat_key, attach_id) = self.state.update(cx, |s, _| {
            let key = slot_chat_key(s, self.slot);
            (key, s.next_attachment_id())
        });
        let runtime = self.state.read(cx).runtime.clone();
        let st = self.state.clone();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(
                    async move { attachment_from_clipboard_image(attach_id, &clip_img, &runtime) },
                )
                .await;
            cx.update(|cx| {
                st.update(cx, |s, cx| match res {
                    Ok(att) => {
                        s.push_attachment(&chat_key, att, cx);
                    }
                    Err(err) => {
                        s.push_toast(err, true);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
        true
    }

    pub(super) fn attach_clipboard_files(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        let jobs: Vec<(String, String, PathBuf)> = self.state.update(cx, |s, _| {
            let key = slot_chat_key(s, self.slot);
            let remaining = MAX_ATTACHMENTS.saturating_sub(s.attachments_for(&key).len());
            paths
                .into_iter()
                .take(remaining.max(1))
                .map(|path| (key.clone(), s.next_attachment_id(), path))
                .collect()
        });
        let runtime = self.state.read(cx).runtime.clone();
        let st = self.state.clone();
        cx.spawn(async move |_, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    jobs.into_iter()
                        .map(|(key, id, path)| (key, read_bounded_attachment(id, path, &runtime)))
                        .collect::<Vec<_>>()
                })
                .await;
            cx.update(|cx| {
                st.update(cx, |s, cx| {
                    for (key, res) in loaded {
                        match res {
                            Ok(att) => {
                                if !s.push_attachment(&key, att, cx) {
                                    break;
                                }
                            }
                            Err(err) => {
                                s.push_toast(err, true);
                                cx.notify();
                            }
                        }
                    }
                });
            });
        })
        .detach();
        true
    }

    pub(super) fn apply_slash(
        &mut self,
        action: SlashAction,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        execute_slash_action(&self.state, self.slot, &mut self.plan_mode, action, cx);
        self.replace_draft("", win, cx);
        self.close_popover(win, cx);
    }

    pub(super) fn submit_slash_command(
        &mut self,
        cmd: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if execute_send_or_queue(&self.state, self.slot, cmd, &mut self.plan_mode, false, cx) {
            self.access_change_notice = None;
            self.replace_draft("", win, cx);
            self.close_popover(win, cx);
        } else {
            self.set_draft(&format!("{cmd} "), win, cx);
        }
    }

    pub(super) fn insert_mention(
        &mut self,
        rel_path: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = replace_mention_in_draft(&self.textarea.read(cx).value(), rel_path);
        self.replace_draft(&next, win, cx);
        self.close_popover(win, cx);
    }

    pub(super) fn send_or_queue(
        &mut self,
        open_in_agent: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.textarea.read(cx).value().trim().to_owned();
        if raw.starts_with('/') && !raw.contains(char::is_whitespace) {
            let cmd = raw.trim_start_matches('/').to_ascii_lowercase();
            match cmd.as_str() {
                "model" | "models" => {
                    self.replace_draft("", win, cx);
                    self.toggle_popover(ComposerPopover::Model, win, cx);
                    return;
                }
                "effort" => {
                    self.replace_draft("", win, cx);
                    self.active_popover = Some(ComposerPopover::Model);
                    self.model_flyout = ModelFlyout::Effort;
                    cx.notify();
                    return;
                }
                "access" | "permissions" => {
                    let active_turn = {
                        let s = self.state.read(cx);
                        resolve_slot_chat_id(s, self.slot).is_some_and(|cid| s.is_chat_busy(&cid))
                    };
                    if active_turn {
                        toast(
                            &self.state,
                            "Wait for the current turn to finish before changing access mode.",
                            false,
                            cx,
                        );
                    } else {
                        self.replace_draft("", win, cx);
                        self.toggle_popover(ComposerPopover::Access, win, cx);
                    }
                    return;
                }
                _ => {}
            }
        }
        if self.answers_open_question(&raw, cx)
            || execute_send_or_queue(
                &self.state,
                self.slot,
                &raw,
                &mut self.plan_mode,
                open_in_agent,
                cx,
            )
        {
            self.access_change_notice = None;
            self.replace_draft("", win, cx);
            self.close_popover(win, cx);
        }
    }

    fn answers_open_question(&self, raw: &str, cx: &mut Context<Self>) -> bool {
        let state = self.state.read(cx);
        let only_text = resolve_slot_chat_id(state, self.slot).is_some_and(|chat| {
            state.attachments_for(&chat).is_empty() && state.context_chips_for(&chat).is_empty()
        });
        only_text
            && !raw.starts_with('/')
            && (self.pane)
                .update(cx, |pane, cx| pane.answer_question_with(raw, cx))
                .unwrap_or(false)
    }

    pub(super) fn cancel_active_turn(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            let key = slot_chat_key(s, self.slot);
            s.cancel_active_send_or_turn(&key, cx);
        });
    }

    pub(in crate::agent) fn is_dictating_slot(&self, cx: &App) -> bool {
        let s = self.state.read(cx);
        let key = slot_chat_key(s, self.slot);
        s.voice_state.dictating_chat_id.as_deref() == Some(key.as_str())
    }

    pub(super) fn start_voice_dictation(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.close_popover_silent(cx);
        self.persist_current_draft(cx);
        let key = slot_chat_key(self.state.read(cx), self.slot);
        self.state
            .update(cx, |s, cx| s.start_or_toggle_voice_dictation(key, cx));
        let focus = if self.is_dictating_slot(cx) {
            self.focus_handle.clone()
        } else {
            self.textarea.focus_handle(cx)
        };
        win.focus(&focus, cx);
    }

    pub(super) fn on_dismiss(
        &mut self,
        _: &DismissOverlay,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_popover.is_some() {
            self.close_popover(win, cx);
        } else if self.is_dictating_slot(cx) {
            self.cancel_voice_dictation(win, cx);
        } else {
            cx.propagate();
        }
    }

    pub(super) fn cancel_voice_dictation(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let key = slot_chat_key(self.state.read(cx), self.slot);
        self.state
            .update(cx, |s, cx| s.stop_voice_dictation_with_mode(false, cx));
        self.sync_chat_draft_state(&key, win, cx);
        let fh = self.textarea.focus_handle(cx);
        win.focus(&fh, cx);
    }

    pub(super) fn stop_voice_and_keep(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let key = slot_chat_key(self.state.read(cx), self.slot);
        self.state
            .update(cx, |s, cx| s.stop_voice_dictation_with_mode(true, cx));
        if self.state.read(cx).voice_state.dictating_chat_id.is_none() {
            self.sync_chat_draft_state(&key, win, cx);
            let fh = self.textarea.focus_handle(cx);
            win.focus(&fh, cx);
        }
    }

    pub(super) fn stop_voice_and_send(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.persist_current_draft(cx);
        let key = slot_chat_key(self.state.read(cx), self.slot);
        if self.state.read(cx).runtime.has_active_voice_worker() {
            let plan_mode = self.plan_mode;
            self.state
                .update(cx, |s, cx| s.begin_voice_stop_and_send(key, plan_mode, cx));
            return;
        }
        let trailing = self
            .state
            .update(cx, |s, cx| s.take_voice_text_for_send(&key, cx));
        let cur = self.textarea.read(cx).value().to_string();
        let combined = crate::state::append_voice_transcript(&cur, &trailing);
        if !combined.trim().is_empty() {
            self.replace_draft(&combined, win, cx);
        }
        self.send_or_queue(false, win, cx);
    }
}
