//! Device preferences, theme preset switching, sidebar enrichment, provider quota state,
//! projectless New chat, linked PR cache, Image Lightbox, and Subagent transcript view.

use gpui::{Context, Window};
use sage_acp_protocol::contract::RuntimeEpoch;
use sage_acp_service::ChildTranscriptRead;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{SidebarEnrichment, UiTheme};

use crate::theme::{DarkThemePreset, SagePalette, apply_sage_theme_preset};

use super::{SubagentTranscriptView, WorkbenchState};

pub const DONE_TRAY_MIN_HEIGHT: f32 = 96.0;
pub const DONE_TRAY_DEFAULT_HEIGHT: f32 = 148.0;
pub const DONE_TRAY_MAX_HEIGHT: f32 = 340.0;

/// Parameters for opening a read-only subagent child transcript view.
#[derive(Debug, Clone)]
pub struct SubagentTranscriptRequest {
    pub parent_chat_id: String,
    pub item_id: String,
    pub child_thread_id: String,
    pub role_label: String,
    pub brand: Option<HarnessBrand>,
    pub model: Option<String>,
}

impl WorkbenchState {
    /// Active finalized palette respecting both `UiTheme` and `DarkThemePreset`.
    pub fn palette(&self) -> SagePalette {
        SagePalette::for_theme_and_preset(self.theme, self.dark_preset)
    }

    /// Switches theme and/or dark preset, persists to `SettingsStore`, and syncs GPUI theme.
    pub fn set_theme_and_preset(
        &mut self,
        theme: UiTheme,
        preset: DarkThemePreset,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.theme = theme;
        self.dark_preset = preset;
        match self.runtime.settings().ui_appearance() {
            Ok(mut appearance) => {
                appearance.theme = theme;
                appearance.dark_theme.preset = preset.as_preset_str().to_owned();
                if let Err(err) = self.runtime.settings().set_ui_appearance(appearance) {
                    self.push_toast(format!("Save theme failed: {err}"), true);
                }
            }
            Err(err) => self.push_toast(format!("Load theme settings failed: {err}"), true),
        }
        apply_sage_theme_preset(theme, preset, window, cx);
        cx.notify();
    }

    pub fn local_device_name(&self) -> &str {
        &self.device_prefs.local_device_name
    }

    pub fn rename_local_device(&mut self, name: Option<&str>, cx: &mut Context<Self>) -> bool {
        let ok = match self.runtime.set_local_device_name(name) {
            Ok(updated) => {
                let label = updated.local_device_name.clone();
                self.device_prefs = updated;
                self.push_toast(format!("Device name set to {label}"), false);
                true
            }
            Err(err) => {
                self.push_toast(format!("Rename device failed: {err}"), true);
                false
            }
        };
        cx.notify();
        ok
    }

    pub fn set_sidebar_enrichment(&mut self, next: SidebarEnrichment, cx: &mut Context<Self>) {
        self.sidebar_enrichment = next;
        if let Err(err) = self.runtime.set_sidebar_enrichment(next) {
            self.push_toast(format!("Save sidebar enrichment failed: {err}"), true);
        }
        cx.notify();
    }

    pub fn set_done_tray_height_live(&mut self, height: f32, cx: &mut Context<Self>) {
        let clamped = if height.is_finite() {
            height
                .round()
                .clamp(DONE_TRAY_MIN_HEIGHT, DONE_TRAY_MAX_HEIGHT)
        } else {
            DONE_TRAY_DEFAULT_HEIGHT
        };
        if (self.done_tray_height - clamped).abs() >= 0.5 {
            self.done_tray_height = clamped;
            cx.notify();
        }
    }

    pub fn persist_done_tray_height(&self) {
        let _ = self.runtime.set_done_tray_height(self.done_tray_height);
    }

    pub fn set_done_tray_height(&mut self, height: f32, cx: &mut Context<Self>) {
        self.set_done_tray_height_live(height, cx);
        self.persist_done_tray_height();
    }

    /// Creates a projectless-by-default `New chat` (switching to Agent mode and reusing
    /// an already-empty untouched private draft when present).
    pub fn create_projectless_new_chat(&mut self, cx: &mut Context<Self>) {
        if self.window_mode != sage_domain::chat::WorkbenchWindowMode::Agent {
            self.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
        }
        if self.is_active_project_private()
            && let Some(cid) = self.active_chat_id.as_deref()
            && self
                .chat_pages
                .get(cid)
                .is_none_or(|l| l.view.turns.is_empty())
        {
            self.active_subagent = None;
            self.return_thread = None;
            cx.notify();
            return;
        }
        match self.runtime.create_private_chat() {
            Ok(chat_id) => {
                self.active_subagent = None;
                self.return_thread = None;
                self.reload_bootstrap();
                self.select_chat(chat_id, cx);
            }
            Err(err) => {
                self.push_toast(format!("New chat failed: {err}"), true);
                cx.notify();
            }
        }
    }

    /// Attaches the active projectless draft chat to `target_project_id` (or switches to it)
    /// and immediately refreshes Git repository status so branch & Overview populate at once.
    pub fn attach_active_chat_to_project(
        &mut self,
        target_project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let target = target_project_id.to_owned();
        if self.is_active_project_private()
            && let Some(cid) = self.active_chat_id.clone()
        {
            match self
                .runtime
                .set_private_chat_project(&cid, Some(target_project_id))
            {
                Ok(()) => {
                    self.reload_bootstrap();
                    self.select_chat(cid, cx);
                    self.refresh_active_repositories_async(target, cx);
                    return;
                }
                Err(err) => {
                    self.push_toast(format!("Attach project failed: {err}"), true);
                    cx.notify();
                    return;
                }
            }
        }
        if self.ensure_project_active(target_project_id, cx) {
            self.refresh_active_repositories_async(target, cx);
            cx.notify();
        }
    }

    /// Detaches from a project into a fresh projectless draft ("Don't work in a project").
    pub fn detach_to_projectless_chat(&mut self, cx: &mut Context<Self>) {
        if self.is_active_project_private() {
            return;
        }
        self.create_projectless_new_chat(cx);
    }

    /// Opens a read-only subagent child transcript view and loads its turns from `AcpService`.
    pub fn open_subagent_transcript(
        &mut self,
        req: SubagentTranscriptRequest,
        cx: &mut Context<Self>,
    ) {
        let SubagentTranscriptRequest {
            parent_chat_id,
            item_id,
            child_thread_id,
            role_label,
            brand,
            model,
        } = req;
        let lookup: Option<(String, String, RuntimeEpoch)> =
            self.chat_pages.get(&parent_chat_id).and_then(|loaded| {
                if let Some(found) = loaded.page.turns.as_slice().iter().find_map(|t| {
                    t.items
                        .as_slice()
                        .iter()
                        .find(|it| it.id.as_str() == item_id)
                }) {
                    return Some((
                        found.project_id.as_str().to_owned(),
                        found.session_id.as_str().to_owned(),
                        found.runtime_epoch,
                    ));
                }
                let sid = loaded.page.current_session_id.as_ref()?;
                let session = loaded
                    .page
                    .sessions
                    .as_slice()
                    .iter()
                    .find(|s| &s.id == sid)?;
                let epoch = session.runtime_epoch?;
                Some((
                    loaded.view.project_id.as_str().to_owned(),
                    sid.as_str().to_owned(),
                    epoch,
                ))
            });

        self.active_subagent = Some(SubagentTranscriptView {
            parent_chat_id: parent_chat_id.clone(),
            child_thread_id: child_thread_id.clone(),
            role_label,
            brand,
            model,
            loading: lookup.is_some(),
            error: lookup
                .is_none()
                .then(|| "No active or stored subagent transcript for this session.".to_owned()),
            snapshot: None,
        });
        self.overlay = None;
        cx.notify();

        let Some((project_id, session_id, epoch)) = lookup else {
            return;
        };
        let rt = self.runtime.clone();
        let target_child = child_thread_id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    rt.read_child_transcript(&crate::runtime::ChildTranscriptRequest {
                        project_id: &project_id,
                        chat_id: &parent_chat_id,
                        session_id: &session_id,
                        runtime_epoch: epoch,
                        item_id: &item_id,
                        child_thread_id: &child_thread_id,
                    })
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if let Some(view) = state.active_subagent.as_mut()
                    && view.child_thread_id == target_child
                {
                    view.loading = false;
                    match result {
                        Ok(
                            ChildTranscriptRead::Current(snap)
                            | ChildTranscriptRead::FromEarlierSession(snap),
                        ) => {
                            view.snapshot = Some(snap);
                            view.error = None;
                        }
                        Ok(ChildTranscriptRead::TooLarge) => {
                            view.error = Some(
                                "Subagent transcript exceeded Sage's bounded retention cap.".into(),
                            );
                        }
                        Err(err) => {
                            view.error = Some(format!("Subagent transcript unavailable: {err}"));
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn close_subagent_transcript(&mut self, cx: &mut Context<Self>) {
        if self.active_subagent.take().is_some() {
            cx.notify();
        }
    }

    /// Refreshes cached PRs for all visible rail chats (fast local SQLite lookup).
    pub fn refresh_chat_pull_requests_cache(&mut self) {
        self.chat_pull_requests.clear();
        for container in self.projects.iter().chain(self.unscoped_chats.iter()) {
            for chat in &container.rail_chats {
                let prs = self.runtime.chat_pull_requests(&chat.id);
                if !prs.is_empty() {
                    self.chat_pull_requests.insert(chat.id.clone(), prs);
                }
            }
        }
    }

    /// Scans a loaded chat's turns for newly mentioned GitHub PR URLs and resolves them off-thread.
    pub(super) fn scan_chat_pull_requests(
        &self,
        chat_id: &str,
        page: &sage_acp_store::AcpChatPage,
    ) {
        let existing = self.chat_pull_requests.get(chat_id);
        let mut urls: Vec<String> = Vec::new();
        for turn in page.turns.as_slice() {
            for item in turn.items.as_slice() {
                let text = match &item.content {
                    sage_acp_store::ItemContent::Text { text, .. }
                    | sage_acp_store::ItemContent::UserPrompt { text } => text.as_str(),
                    _ => continue,
                };
                for token in text.split_whitespace() {
                    let clean = token.trim_matches(|c: char| "()[]<>\"'.,;".contains(c));
                    if clean.starts_with("https://github.com/")
                        && clean.contains("/pull/")
                        && !urls.iter().any(|u| u == clean)
                        && !existing.is_some_and(|list| list.iter().any(|p| p.url == clean))
                    {
                        urls.push(clean.to_owned());
                        if urls.len() >= 8 {
                            break;
                        }
                    }
                }
            }
        }
        if !urls.is_empty() {
            self.runtime
                .sync_chat_pull_requests_async(chat_id.to_owned(), urls);
        }
    }
}
