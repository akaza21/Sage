//! Debounced Find-in-page, clipboard helpers, and pinned web app persistence for `BrowserPane`.

use std::time::Duration;

use gpui::{App, ClipboardItem, Context, Entity, Window};

use crate::state::WorkbenchState;

use super::BrowserPane;
use super::fetch;
use super::worker::WorkerCommand;

const FIND_DEBOUNCE: Duration = Duration::from_millis(150);

impl BrowserPane {
    fn clear_find_runtime(&mut self) {
        self.find_matches = None;
        self.find_task = None;
        self.find_in_flight = false;
        self.find_pending_step = 0;
        if let Some(worker) = &self.worker {
            self.find_seq = self.find_seq.wrapping_add(1);
            worker.submit_command(self.find_seq, WorkerCommand::ClearFind);
        }
    }

    pub(super) fn run_find_in_page(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        if query.trim().is_empty() {
            self.clear_find_runtime();
            cx.notify();
            return;
        }
        if self.worker.is_none() {
            self.find_matches = Some(super::find_in_page::FindResult::default());
            self.find_task = None;
            cx.notify();
            return;
        }
        self.find_seq = self.find_seq.wrapping_add(1);
        self.find_pending_step = 0;
        let seq = self.find_seq;
        self.find_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIND_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                if this.find_seq != seq || !this.find_open {
                    return;
                }
                if let Some(worker) = &this.worker {
                    this.find_in_flight = true;
                    worker.submit_command(seq, WorkerCommand::Find { query, step: 0 });
                } else {
                    this.find_matches = Some(super::find_in_page::FindResult::default());
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn step_find_in_page(&mut self, delta: i32, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        if query.trim().is_empty() {
            return;
        }
        self.find_task = None;
        if self.find_in_flight {
            // KK4: coalesce rapid Enter/Shift+Enter presses while a Find step is in flight.
            self.find_pending_step = self.find_pending_step.saturating_add(delta);
            return;
        }
        self.find_seq = self.find_seq.wrapping_add(1);
        let seq = self.find_seq;
        if let Some(worker) = &self.worker {
            self.find_in_flight = true;
            worker.submit_command(seq, WorkerCommand::Find { query, step: delta });
        } else {
            self.find_matches = Some(super::find_in_page::FindResult::default());
        }
        cx.notify();
    }

    pub(super) fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.clear_find_runtime();
        // II1: return keyboard focus to the live page (or pane) so Ctrl+F and typing keep working.
        window.focus(
            if self.is_live() {
                &self.preview_focus
            } else {
                &self.pane_focus
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn copy_current_url(&mut self, cx: &mut Context<Self>) {
        self.menu_open = false;
        let url = self
            .current_url
            .clone()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| self.url_input.read(cx).value().trim().to_owned());
        if url.is_empty() {
            self.toast("No URL to copy.", true, cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        self.toast("URL copied to clipboard.", false, cx);
    }

    pub(super) fn sync_pinned_apps(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let next = self
            .state
            .read(cx)
            .active_project
            .as_ref()
            .map(|p| p.id.clone());
        if next != self.pinned_project_id {
            self.pinned_project_id = next.clone();
            self.refresh_pinned_apps_async(next, cx);
        }
    }

    pub(super) fn refresh_pinned_apps_async(
        &mut self,
        project_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        self.pin_task = Some(cx.spawn(async move |this, cx| {
            let apps = cx
                .background_executor()
                .spawn(async move { runtime.pinned_apps(project_id.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pinned_apps = apps;
                cx.notify();
            });
        }));
    }

    pub(super) fn toggle_pin_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        crate::popover::PopoverDismissRegistry::unregister("browser-menu", cx);
        self.pin_form_open = !self.pin_form_open;
        if self.pin_form_open {
            let seed = self
                .current_url
                .clone()
                .unwrap_or_else(|| self.url_input.read(cx).value().to_string());
            if !seed.trim().is_empty() {
                self.pin_url_input
                    .update(cx, |input, cx| input.set_value(seed, window, cx));
            }
            if let Some(title) = self.tab_title().filter(|t| !t.trim().is_empty()) {
                self.pin_title_input
                    .update(cx, |input, cx| input.set_value(title, window, cx));
            }
        }
        cx.notify();
    }

    pub(crate) fn is_url_pinned(&self, url: &str) -> bool {
        self.pinned_apps.iter().any(|app| app.url == url)
    }

    /// Single shared Pin / Unpin toggle (`P3-13`, `P3-7`, `T6`) used for both live and sleeping tabs.
    /// Serialized per normalized URL so rapid double-clicks cannot interleave add/remove races.
    pub(crate) fn toggle_pin_url_for_state(
        state: Entity<WorkbenchState>,
        browser: Option<gpui::WeakEntity<BrowserPane>>,
        title: Option<String>,
        url: String,
        cx: &mut App,
    ) {
        static IN_FLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
            std::sync::OnceLock::new();
        struct PinFlightGuard(String);
        impl Drop for PinFlightGuard {
            fn drop(&mut self) {
                if let Some(m) = IN_FLIGHT.get() {
                    super::cdp_wire::lock(m).remove(&self.0);
                }
            }
        }
        let normalized = match fetch::validate_and_normalize_url(&url) {
            Ok(u) => u.to_string(),
            Err(err) => {
                state.update(cx, |s, cx| {
                    s.push_toast(err, true);
                    cx.notify();
                });
                return;
            }
        };
        let guard = {
            let set = IN_FLIGHT.get_or_init(Default::default);
            let mut g = super::cdp_wire::lock(set);
            if !g.insert(normalized.clone()) {
                return;
            }
            PinFlightGuard(normalized.clone())
        };
        let label = title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| super::omnibox::format_display_url(&normalized, false));
        let pane_project = browser
            .as_ref()
            .and_then(|w| w.upgrade())
            .map(|b| b.read(cx).pinned_project_id.clone());
        let (runtime, project_id) = {
            let s = state.read(cx);
            (
                s.runtime.clone(),
                pane_project.unwrap_or_else(|| s.active_project.as_ref().map(|p| p.id.clone())),
            )
        };
        cx.spawn(async move |cx| {
            let _guard = guard;
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let existing = runtime
                        .pinned_apps(project_id.as_deref())
                        .into_iter()
                        .find(|a| a.url == url || a.url == normalized);
                    if let Some(app) = existing {
                        runtime
                            .delete_pinned_app(&app.id, project_id.as_deref())
                            .map(|updated| (false, updated))
                    } else {
                        runtime
                            .add_pinned_app(&label, &normalized, project_id.as_deref())
                            .map(|updated| (true, updated))
                    }
                })
                .await;
            state.update(cx, |s, cx| {
                match outcome {
                    Ok((pinned, updated)) => {
                        if let Some(b) = browser {
                            let _ = b.update(cx, |pane, cx| {
                                pane.pinned_apps = updated;
                                cx.notify();
                            });
                        }
                        s.pinned_apps_rev = s.pinned_apps_rev.wrapping_add(1);
                        s.rail_revision = s.rail_revision.wrapping_add(1);
                        s.push_toast(
                            if pinned {
                                "Pinned web app saved."
                            } else {
                                "Pinned web app removed."
                            },
                            false,
                        );
                    }
                    Err(err) => s.push_toast(format!("Could not update pinned app: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn submit_pin_app(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let title = self.pin_title_input.read(cx).value().to_string();
        let raw_url = self.pin_url_input.read(cx).value().to_string();
        let normalized = match fetch::validate_and_normalize_url(&raw_url) {
            Ok(url) => url.to_string(),
            Err(err) => {
                self.toast(err, true, cx);
                return;
            }
        };
        let runtime = self.state.read(cx).runtime.clone();
        let project_id = self.pinned_project_id.clone();
        self.pin_task = Some(cx.spawn(async move |this, cx| {
            let outcome =
                cx.background_executor()
                    .spawn(async move {
                        runtime.add_pinned_app(&title, &normalized, project_id.as_deref())
                    })
                    .await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(updated) => {
                        this.pinned_apps = updated;
                        this.pin_form_open = false;
                        this.pending_clear_pin_inputs = true;
                        this.state.update(cx, |s, cx| {
                            s.rail_revision = s.rail_revision.wrapping_add(1);
                            s.push_toast("Pinned web app saved.", false);
                            cx.notify();
                        });
                    }
                    Err(err) => this.toast(format!("Could not pin app: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }
}
