//! DOM Annotate inspection, debounced Find-in-page, clipboard helpers,
//! and pinned web app persistence for `BrowserPane`.

use std::time::Duration;

use gpui::{ClipboardItem, Context, Window};
use url::Url;

use crate::state::DRAFT_CHAT_KEY;

use super::BrowserPane;
use super::chromium::InspectedElement;
use super::fetch;
use super::viewport_hygiene::sanitize_url_for_prompt;
use super::worker::WorkerCommand;

const FIND_DEBOUNCE: Duration = Duration::from_millis(150);

impl BrowserPane {
    pub(super) fn dispatch_inspect(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let chat_key = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let seq = self.nav_seq;
        worker.submit_command(seq, WorkerCommand::Inspect { x, y, chat_key });
    }

    pub(super) fn run_find_in_page(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        if query.trim().is_empty() {
            self.find_matches = None;
            self.find_task = None;
            if let Some(worker) = &self.worker {
                self.find_seq = self.find_seq.wrapping_add(1);
                worker.submit_command(self.find_seq, WorkerCommand::ClearFind(None));
            }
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
        let seq = self.find_seq;
        self.find_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIND_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                if this.find_seq != seq || !this.find_open {
                    return;
                }
                if let Some(worker) = &this.worker {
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
        self.find_seq = self.find_seq.wrapping_add(1);
        let seq = self.find_seq;
        if let Some(worker) = &self.worker {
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
        self.find_matches = None;
        self.find_task = None;
        // II2: compute immediate post-close Desktop viewport (+FIND_BAR_HEIGHT) so ClearFind
        // clears highlights and resizes in one clean frame with zero bottom dark strip.
        let resize_after = if self.viewport == super::DeviceViewport::Desktop
            && let Some((w, h, scale_x100)) = self.measured_layout.get()
        {
            let next_h = h.saturating_add(super::find_in_page::FIND_BAR_HEIGHT);
            self.measured_layout.set(Some((w, next_h, scale_x100)));
            self.resize_task = None;
            let vp = self.effective_viewport();
            self.last_synced_desktop_vp = Some((vp.css_width, vp.css_height));
            self.last_synced_display_scale = vp.display_scale;
            Some(vp)
        } else {
            None
        };
        if let Some(worker) = &self.worker {
            self.find_seq = self.find_seq.wrapping_add(1);
            worker.submit_command(self.find_seq, WorkerCommand::ClearFind(resize_after));
        }
        // II1: return keyboard focus to the live page (or pane) so Ctrl+F and typing keep working.
        if self.is_live() {
            window.focus(&self.preview_focus, cx);
        } else {
            window.focus(&self.pane_focus, cx);
        }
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
        }
        cx.notify();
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

    pub(super) fn delete_pinned_app(&mut self, id: String, cx: &mut Context<Self>) {
        self.confirm_delete_pin_id = None;
        let runtime = self.state.read(cx).runtime.clone();
        let project_id = self.pinned_project_id.clone();
        self.pin_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { runtime.delete_pinned_app(&id, project_id.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(updated) => {
                        this.pinned_apps = updated;
                        this.state.update(cx, |s, cx| {
                            s.rail_revision = s.rail_revision.wrapping_add(1);
                            s.push_toast("Pinned web app removed.", false);
                            cx.notify();
                        });
                    }
                    Err(err) => this.toast(format!("Could not remove app: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn push_inspected_context(
        &mut self,
        chat_key: String,
        el: InspectedElement,
        cx: &mut Context<Self>,
    ) {
        let safe_url = sanitize_url_for_prompt(&el.url);
        let host = Url::parse(&safe_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| safe_url.clone());
        let label = format!("DOM {} @ {host}", el.selector);
        let mut payload = format!(
            "[Untrusted page element]\n[Context: DOM {} @ {}]\nTag: <{}>\n\
             Rect: ({:.0}, {:.0}, {:.0}x{:.0})",
            el.selector, safe_url, el.tag, el.rect[0], el.rect[1], el.rect[2], el.rect[3]
        );
        if !el.id.is_empty() {
            payload.push_str(&format!("\nID: #{}", el.id));
        }
        if !el.classes.is_empty() {
            payload.push_str(&format!("\nClasses: {}", el.classes.join(", ")));
        }
        if !el.accessible_label.is_empty() {
            payload.push_str(&format!("\nLabel: {}", el.accessible_label));
        }
        if !el.text_snippet.is_empty() {
            payload.push_str(&format!("\nText: {}", el.text_snippet));
        }
        self.last_inspected = Some(format!("Added {label}"));
        self.state.update(cx, |s, cx| {
            if s.push_context_chip(&chat_key, label, payload, cx) {
                s.push_toast(format!("DOM context added: {}", el.selector), false);
            }
            cx.notify();
        });
    }
}
