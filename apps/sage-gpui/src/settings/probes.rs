//! Background-executor probes (`Task<()>`) for `SettingsView` — zero I/O inside `render()`.

use gpui::Context;

use super::SettingsView;
use super::actions::harness_signature;
use super::sections::VoiceRuntimeStatus;

impl SettingsView {
    pub(super) fn refresh_harness_models(&mut self, cx: &mut Context<Self>) {
        let (runtime, target_id, sig) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.selected_harness_id.clone(),
                harness_signature(&s.harnesses),
            )
        };
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        self.harness_signature = sig;
        let Some(harness_id) = target_id else {
            self.harness_models.clear();
            self.harness_models_for = None;
            self.harness_models_loaded = true;
            self.harness_models_loading = false;
            self.models_task = None;
            cx.notify();
            return;
        };

        self.harness_models_for = Some(harness_id.clone());
        self.harness_models_loading = true;
        cx.notify();

        self.models_task = Some(cx.spawn(async move |this, cx| {
            let models = cx
                .background_executor()
                .spawn(async move { runtime.models_for_harness(&harness_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.models_seq != seq {
                    return;
                }
                this.harness_models = models;
                this.harness_models_loaded = true;
                this.harness_models_loading = false;
                this.models_task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_resources(&mut self, cx: &mut Context<Self>) {
        if self.resources_loading {
            return;
        }
        self.resources_loading = true;
        let runtime = self.state.read(cx).runtime.clone();
        cx.notify();

        self.resource_task = Some(cx.spawn(async move |this, cx| {
            let (snap, terminals) = cx
                .background_executor()
                .spawn(async move {
                    let snap = runtime.sample_resources();
                    let terminals = runtime.terminals().active_session_count().unwrap_or(0);
                    (snap, terminals)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.resource_snapshot = Some(snap);
                this.active_terminals = terminals;
                this.resources_loading = false;
                this.resource_task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_pinned_apps(&mut self, cx: &mut Context<Self>) {
        let (runtime, project_id) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.active_project.as_ref().map(|p| p.id.clone()),
            )
        };
        self.pinned_project_id = project_id.clone();
        self.confirm_delete_pinned = None;
        self.pinned_apps_loading = true;
        cx.notify();

        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let apps = cx
                .background_executor()
                .spawn(async move { runtime.pinned_apps(project_id.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pinned_apps = apps;
                this.pinned_apps_loaded = true;
                this.pinned_apps_loading = false;
                this.pinned_apps_task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn delete_pinned_app(&mut self, app_id: String, cx: &mut Context<Self>) {
        let (runtime, project_id) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.active_project.as_ref().map(|p| p.id.clone()),
            )
        };
        self.confirm_delete_pinned = None;
        self.pinned_apps_loading = true;
        cx.notify();

        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.delete_pinned_app(&app_id, project_id.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pinned_apps_loaded = true;
                this.pinned_apps_loading = false;
                this.pinned_apps_task = None;
                match result {
                    Ok(apps) => {
                        this.pinned_apps = apps;
                        this.state.update(cx, |s, cx| {
                            s.push_toast("Removed pinned web app.", false);
                            cx.notify();
                        });
                    }
                    Err(err) => {
                        this.state.update(cx, |s, cx| {
                            s.push_toast(format!("Failed to delete pinned app: {err}"), true);
                            cx.notify();
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_voice_status(&mut self, cx: &mut Context<Self>) {
        if self.voice_loading {
            return;
        }
        self.voice_loading = true;
        let runtime = self.state.read(cx).runtime.clone();
        cx.notify();

        self.voice_task = Some(cx.spawn(async move |this, cx| {
            let (prefs, probe) = cx
                .background_executor()
                .spawn(async move {
                    let prefs = runtime.settings().voice_preferences().unwrap_or_default();
                    let probe = VoiceRuntimeStatus::probe(runtime.profile_dir());
                    (prefs, probe)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.voice_prefs = prefs;
                this.voice_probe = Some(probe);
                this.voice_loading = false;
                this.voice_task = None;
                cx.notify();
            });
        }));
    }
}
