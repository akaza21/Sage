//! Draft submission, attachment loading, slash-command routing, and cancel actions for `ComposerView`.

use std::path::PathBuf;

use gpui::{App, AppContext as _, Context, Focusable as _, Window};

use super::attachment_io::{
    ArtifactImageChip, attach_artifact_image_in_background, attach_in_background,
    attachment_from_clipboard_image, read_bounded_attachment,
};
use super::busy_send::{ACCESS_WAITS_FOR_THE_TURN, MenuCommand};
use super::dispatch::{execute_send_or_queue, execute_slash_action};
use super::inline_popovers::SlashAction;
use super::queued::replace_mention_in_draft;
use super::target::slot_project;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::agent::artifact_surface::{
    ArtifactDragPayload, ArtifactOrigin, workspace_media_manifest_json,
};
use crate::agent::resolve_slot_chat_id;
use sage_gpui_core::native_dialog::{FileFilter, pick_single_file};
use sage_gpui_core::shell_shared::keybindings::DismissOverlay;
use sage_gpui_core::state::{MAX_ATTACHMENTS, append_voice_transcript};
use sage_gpui_core::ui::toast;

impl ComposerView {
    pub(super) fn toggle_plan_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plan_mode = !self.plan_mode;
        let (key, on) = (self.chat_key(cx), self.plan_mode);
        self.state.update(cx, |s, cx| {
            s.set_plan_mode(&key, on);
            cx.notify();
        });
        self.close_popover(window, cx);
    }

    pub(super) fn pick_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover(window, cx);
        let chat_key = self.chat_key(cx);
        let (id, folder) = self.state.update(cx, |s, _| {
            let folder = slot_project(s, self.slot).and_then(|project| {
                s.runtime
                    .project_root_display_dir(s.active_host_id(), &project.id)
            });
            (s.next_attachment_id(), folder)
        });
        let filters = vec![
            FileFilter {
                label: "All files (*.*)",
                pattern: "*.*",
            },
            FileFilter {
                label: "Images (*.png, *.jpg, *.jpeg, *.webp, *.bmp)",
                pattern: "*.png;*.jpg;*.jpeg;*.webp;*.bmp",
            },
        ];
        let state = self.state.clone();
        pick_single_file(
            window,
            "Attach file",
            folder,
            filters,
            move |path, cx| {
                let load = move |runtime: &_| vec![read_bounded_attachment(id, &path, runtime)];
                attach_in_background(&state, chat_key, load, cx);
            },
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
        let state = self.state.clone();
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
                let runtime = state.read(cx).runtime.clone();
                let id = harness_id.clone();
                let toast_id = state.update(cx, |s, cx| {
                    s.push_progress_toast(format!("Verifying {harness_name} binary…"), cx)
                });
                let saved = cx.background_spawn(async move {
                    let mut overrides = runtime.harness_overrides().into_iter();
                    let known = overrides.find(|known| known.harness_id == id);
                    let folder = known.and_then(|known| known.config_dir);
                    let path = path.display().to_string();
                    runtime.save_harness_override(&id, Some(&path), folder.as_deref())
                });
                cx.spawn(async move |cx| {
                    let saved = saved.await;
                    state.update(cx, |s, cx| {
                        let text = match &saved {
                            Ok(_) => {
                                s.reload_bootstrap();
                                s.request_harness_models_async(harness_id, cx);
                                format!("Saved {harness_name} binary path; harnesses refreshed.")
                            }
                            Err(error) => {
                                format!("Could not verify {harness_name} binary: {error}")
                            }
                        };
                        s.finish_progress_toast(toast_id, text, saved.is_err(), cx);
                    });
                })
                .detach();
            },
            cx,
        );
    }

    pub(super) fn attach_artifact_drop(
        &mut self,
        drag: &ArtifactDragPayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.chat_key(cx);
        let is_image = drag.image.is_some() || drag.kind.eq_ignore_ascii_case("image");
        let (chip_key, label, title) = (
            format!("art-reference:{}", drag.artifact_id),
            format!("@{}", drag.title),
            drag.title.clone(),
        );
        if is_image {
            let lookup = drag.image.is_none().then(|| {
                let s = self.state.read(cx);
                let host = s.active_host_id();
                let pid = s.active_project.as_ref().map(|p| p.id.clone())?;
                let cid = s.active_chat_id.clone();
                let catalog = s.active_chat_artifact_catalog_shared();
                let art = catalog.iter().find(|a| a.id == drag.artifact_id)?;
                if art.is_metadata_only() {
                    return cid.map(|chat_id| {
                        super::attachment_io::ArtifactImageLookup::DbArtifact {
                            host,
                            project_id: pid,
                            chat_id,
                            artifact_id: art.id.clone(),
                        }
                    });
                }
                let raw = if art.markdown.trim().is_empty()
                    && let ArtifactOrigin::WorkspaceFile { resource, .. } = &art.origin
                {
                    workspace_media_manifest_json(resource, &art.lang)?
                } else {
                    art.markdown.clone()
                };
                (!raw.trim().is_empty()).then_some(super::attachment_io::ArtifactImageLookup::Raw {
                    project_id: pid,
                    raw,
                })
            });
            if matches!(lookup, Some(None)) {
                self.state.update(cx, |s, cx| {
                    s.push_toast(format!("Could not load image \"{title}\"."), true);
                    cx.notify();
                });
                self.focus_text(window, cx);
                return;
            }
            let payload = format!(
                "Referenced image artifact id=\"{}\" (\"{}\").",
                drag.artifact_id, drag.title
            );
            let chip = ArtifactImageChip {
                chip_key,
                label,
                payload,
            };
            attach_artifact_image_in_background(
                &self.state,
                key,
                title,
                chip,
                drag.image.clone(),
                lookup.flatten(),
                cx,
            );
            self.focus_text(window, cx);
            return;
        }
        let payload = format!(
            "Referenced artifact id=\"{}\" (\"{}\", {}).",
            drag.artifact_id, drag.title, drag.kind
        );
        self.state.update(cx, |s, cx| {
            s.upsert_deduped_context_chip(&key, chip_key, label, payload, Vec::new(), cx);
            s.push_toast(format!("Attached \"{title}\" to composer."), false);
            cx.notify();
        });
        self.focus_text(window, cx);
    }

    pub(super) fn attach_clipboard_image(
        &mut self,
        image: gpui::Image,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = self.state.update(cx, |s, _| s.next_attachment_id());
        let load = move |runtime: &_| vec![attachment_from_clipboard_image(id, &image, runtime)];
        attach_in_background(&self.state, self.chat_key(cx), load, cx);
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
        let key = self.chat_key(cx);
        let files: Vec<_> = self.state.update(cx, |s, _| {
            let room = MAX_ATTACHMENTS.saturating_sub(s.attachments_for(&key).len());
            let paths = paths.into_iter().take(room.max(1));
            paths.map(|path| (s.next_attachment_id(), path)).collect()
        });
        let load = move |runtime: &_| {
            let files = files.into_iter();
            files
                .map(|(id, path)| read_bounded_attachment(id, &path, runtime))
                .collect()
        };
        attach_in_background(&self.state, key, load, cx);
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
        match MenuCommand::parse(&raw) {
            Some(MenuCommand::Model) => {
                self.replace_draft("", win, cx);
                self.toggle_popover(ComposerPopover::Model, win, cx);
                return;
            }
            Some(MenuCommand::Effort) => {
                self.replace_draft("", win, cx);
                self.active_popover = Some(ComposerPopover::Model);
                self.model_flyout = ModelFlyout::Effort;
                cx.notify();
                return;
            }
            Some(MenuCommand::Access) => {
                if !self.refuses_access_change(cx) {
                    self.replace_draft("", win, cx);
                    self.toggle_popover(ComposerPopover::Access, win, cx);
                }
                return;
            }
            None => {}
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

    pub(super) fn refuses_access_change(&self, cx: &mut Context<Self>) -> bool {
        let s = self.state.read(cx);
        let busy = resolve_slot_chat_id(s, self.slot).is_some_and(|chat| s.is_chat_busy(&chat));
        if busy {
            toast(&self.state, ACCESS_WAITS_FOR_THE_TURN, false, cx);
        }
        busy
    }

    pub(super) fn cancel_active_turn(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let key = self.chat_key(cx);
        self.state
            .update(cx, |s, cx| s.cancel_active_send_or_turn(&key, cx));
    }

    pub(in crate::agent) fn is_dictating_slot(&self, cx: &App) -> bool {
        let dictating = &self.state.read(cx).voice_state.dictating_chat_id;
        dictating.as_ref() == Some(&self.chat_key(cx))
    }

    pub(super) fn start_voice_dictation(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.close_popover_silent(cx);
        self.persist_current_draft(cx);
        let key = self.chat_key(cx);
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
        self.stop_voice(false, win, cx);
    }

    pub(super) fn stop_voice_and_keep(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.stop_voice(true, win, cx);
    }

    fn stop_voice(&mut self, keep: bool, win: &mut Window, cx: &mut Context<Self>) {
        let key = self.chat_key(cx);
        self.state
            .update(cx, |s, cx| s.stop_voice_dictation_with_mode(keep, cx));
        if !keep || self.state.read(cx).voice_state.dictating_chat_id.is_none() {
            self.sync_chat_draft_state(&key, win, cx);
            self.focus_text(win, cx);
        }
    }

    pub(super) fn stop_voice_and_send(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.persist_current_draft(cx);
        let key = self.chat_key(cx);
        if self.state.read(cx).runtime.has_active_voice_worker() {
            let plan_mode = self.plan_mode;
            self.state
                .update(cx, |s, cx| s.begin_voice_stop_and_send(key, plan_mode, cx));
            return;
        }
        let trailing = self
            .state
            .update(cx, |s, cx| s.take_voice_text_for_send(&key, cx));
        let combined = append_voice_transcript(&self.textarea.read(cx).value(), &trailing);
        if !combined.trim().is_empty() {
            self.replace_draft(&combined, win, cx);
        }
        self.send_or_queue(false, win, cx);
    }
}
