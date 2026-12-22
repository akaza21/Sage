//! Debounced Find-in-page, clipboard helpers, and pinned web app persistence for `BrowserPane`.

use std::time::Duration;

use gpui::{App, Context, Entity, Window};
use sage_workbench_store::{PinnedAppRecord, PinnedAppStore};

use crate::state::{BrowserTabMetaPatch, WorkbenchState};

use super::BrowserPane;
use super::fetch;
use super::omnibox_rules::origin_of_url;
use super::snapshot_cache::scrub_pinned_app_snapshot;
use super::worker::WorkerCommand;
use crate::ui::{copy_and_toast, toast};

/// Normalizes a URL for pin matching by clearing any `#fragment` while keeping distinct paths.
pub fn normalize_pin_url(raw: &str) -> Option<String> {
    let mut parsed = fetch::validate_and_normalize_url(raw).ok()?;
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

/// Resolves whether a browser tab matches a pinned app, honoring an explicit `pinned_app_id`
/// across in-origin redirects and falling back to fragment-stripped canonical URL equality.
pub fn match_pinned_app<'a>(
    pinned_apps: &'a [PinnedAppRecord],
    pinned_app_id: Option<&str>,
    url: &str,
) -> Option<&'a PinnedAppRecord> {
    if let Some(aid) = pinned_app_id
        && let Some(app) = pinned_apps.iter().find(|a| a.id == aid)
    {
        let same_origin = url.trim().is_empty()
            || origin_of_url(url).as_deref() == Some(app.allowed_origin.as_str());
        if same_origin {
            return Some(app);
        }
    }
    let norm = normalize_pin_url(url)?;
    pinned_apps
        .iter()
        .find(|app| normalize_pin_url(&app.url).as_deref() == Some(norm.as_str()))
}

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

    pub(super) fn active_url_or_input(&self, cx: &Context<Self>) -> String {
        self.current_url
            .clone()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| self.url_input.read(cx).value().trim().to_owned())
    }

    pub(super) fn copy_current_url(&mut self, cx: &mut Context<Self>) {
        self.menu_open = false;
        let url = self.active_url_or_input(cx);
        if url.is_empty() {
            toast(&self.state, "No URL to copy.", true, cx);
            return;
        }
        copy_and_toast(&self.state, url, "URL copied to clipboard.", cx);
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
        let cur_rev = PinnedAppStore::current_rev();
        if next != self.pinned_project_id {
            self.pinned_project_id = next.clone();
            self.applied_pinned_rev = 0;
            self.refresh_pinned_apps_async(next, cur_rev, cx);
        } else if cur_rev > self.applied_pinned_rev && self.pin_refresh_task.is_none() {
            self.refresh_pinned_apps_async(next, cur_rev, cx);
        }
    }

    fn apply_pinned_apps(
        &mut self,
        expected_pid: &Option<String>,
        rev: u64,
        apps: Vec<sage_workbench_store::PinnedAppRecord>,
        cx: &mut Context<Self>,
    ) {
        if self.pinned_project_id != *expected_pid || rev < self.applied_pinned_rev {
            return;
        }
        self.applied_pinned_rev = rev;
        self.pinned_apps = apps;
        cx.notify();
    }

    pub(super) fn refresh_pinned_apps_async(
        &mut self,
        project_id: Option<String>,
        attempted_rev: u64,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let expected_pid = project_id.clone();
        self.pin_refresh_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { runtime.pinned_apps(project_id.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pin_refresh_task = None;
                match outcome {
                    Ok((rev, apps)) => {
                        this.apply_pinned_apps(&expected_pid, rev.max(attempted_rev), apps, cx);
                    }
                    Err(err) => {
                        if this.pinned_project_id == expected_pid {
                            this.applied_pinned_rev = this.applied_pinned_rev.max(attempted_rev);
                        }
                        tracing::warn!(error = %err, "Failed to load pinned web apps");
                        let msg = format!("Could not load pinned apps: {err}");
                        toast(&this.state, msg, true, cx);
                    }
                }
            });
        }));
    }

    pub(super) fn toggle_pin_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        crate::popover::PopoverDismissRegistry::unregister("browser-menu", cx);
        self.pin_form_open = !self.pin_form_open;
        if self.pin_form_open {
            let seed = self.active_url_or_input(cx);
            if !seed.is_empty() {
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

    pub fn is_url_pinned(&self, url: &str) -> bool {
        match_pinned_app(&self.pinned_apps, None, url).is_some()
    }

    /// Removes a pinned web app by its exact SQLite `app_id`, clearing bound tab identities and
    /// scrubbing its cached snapshot (`A2`, `A3`, `T1.2`).
    pub(crate) fn unpin_app_by_id_for_state(
        state: Entity<WorkbenchState>,
        app_id: String,
        cx: &mut App,
    ) {
        let (runtime, project_id, profile_dir) = state.update(cx, |s, cx| {
            s.clear_pinned_app_binding(&app_id, cx);
            (
                s.runtime.clone(),
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.runtime.profile_dir().to_path_buf(),
            )
        });
        cx.spawn(async move |cx| {
            let id_for_db = app_id.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    scrub_pinned_app_snapshot(&profile_dir, &id_for_db);
                    runtime.delete_pinned_app(&id_for_db, project_id.as_deref())
                })
                .await;
            state.update(cx, |s, cx| {
                match outcome {
                    Ok(_) => {
                        s.pinned_apps_rev = s.pinned_apps_rev.wrapping_add(1);
                        s.rail_revision = s.rail_revision.wrapping_add(1);
                        s.push_toast("Pinned web app removed.", false);
                    }
                    Err(err) => s.push_toast(format!("Could not remove pinned app: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Single shared Pin / Unpin toggle (`W51-P3-3`): executes one atomic SQLite transaction via
    /// `runtime.toggle_pinned_app`, safe across rapid clicks, sleeping tabs, refreshes, and panes.
    pub(crate) fn toggle_pin_url_for_state(
        state: Entity<WorkbenchState>,
        tab_id: Option<u64>,
        browser: Option<gpui::WeakEntity<BrowserPane>>,
        title: Option<String>,
        url: String,
        cx: &mut App,
    ) {
        let normalized = match fetch::validate_and_normalize_url(&url) {
            Ok(u) => u.to_string(),
            Err(err) => {
                toast(&state, err, true, cx);
                return;
            }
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
        let expected_pid = project_id.clone();
        let bind_url = normalized.clone();
        cx.spawn(async move |cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    runtime.toggle_pinned_app(&label, &normalized, project_id.as_deref())
                })
                .await;
            state.update(cx, |s, cx| {
                match outcome {
                    Ok((pinned, rev, updated)) => {
                        if let Some(tid) = tab_id {
                            let bound = pinned.then(|| {
                                match_pinned_app(&updated, None, &bind_url).map(|a| a.id.clone())
                            });
                            s.apply_browser_tab_patch(
                                tid,
                                BrowserTabMetaPatch {
                                    pinned_app_id: Some(bound.flatten()),
                                    ..Default::default()
                                },
                                cx,
                            );
                        }
                        if let Some(b) = browser {
                            let _ = b.update(cx, |pane, cx| {
                                pane.apply_pinned_apps(&expected_pid, rev, updated, cx);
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
                toast(&self.state, err, true, cx);
                return;
            }
        };
        let runtime = self.state.read(cx).runtime.clone();
        let project_id = self.pinned_project_id.clone();
        let expected_pid = project_id.clone();
        self.pin_task = Some(cx.spawn(async move |this, cx| {
            let outcome =
                cx.background_executor()
                    .spawn(async move {
                        runtime.add_pinned_app(&title, &normalized, project_id.as_deref())
                    })
                    .await;
            let _ = this.update(cx, |this, cx| {
                this.pin_task = None;
                match outcome {
                    Ok((rev, updated)) => {
                        this.apply_pinned_apps(&expected_pid, rev, updated, cx);
                        this.pin_form_open = false;
                        this.pending_clear_pin_inputs = true;
                        this.state.update(cx, |s, cx| {
                            s.pinned_apps_rev = s.pinned_apps_rev.wrapping_add(1);
                            s.rail_revision = s.rail_revision.wrapping_add(1);
                            s.push_toast("Pinned web app saved.", false);
                            cx.notify();
                        });
                    }
                    Err(err) => toast(&this.state, err.to_string(), true, cx),
                }
                cx.notify();
            });
        }));
    }
}
