//! Device preferences, theme preset switching, sidebar enrichment, provider quota state,
//! projectless New chat, linked PR cache, Image Lightbox, and Subagent transcript view.

use gpui::{Context, Window};
use sage_workbench_store::{SidebarEnrichment, UiTheme};

use crate::theme::{DarkThemePreset, SagePalette, apply_sage_theme_preset};

use super::{ActiveOverlay, PendingTerminalCommand, SettingsSection, WorkbenchState};

pub const DONE_TRAY_MIN_HEIGHT: f32 = 96.0;
pub const DONE_TRAY_DEFAULT_HEIGHT: f32 = 148.0;
pub const DONE_TRAY_MAX_HEIGHT: f32 = 340.0;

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

    pub fn sidebar_inbox_prefs(&self) -> (&'static str, &'static str, &'static str, bool) {
        let d = SidebarEnrichment::DEFAULT_INBOX_PREFS;
        self.runtime.settings().sidebar_inbox_prefs().unwrap_or(d)
    }

    pub fn set_sidebar_row_flags(
        &mut self,
        ts: Option<bool>,
        badges: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_show_timestamps = ts.unwrap_or(self.sidebar_show_timestamps);
        self.sidebar_show_badges = badges.unwrap_or(self.sidebar_show_badges);
        self.persist_agent_rail_view();
        cx.notify();
    }

    pub fn set_inbox_display_option(
        &mut self,
        g: Option<&str>,
        s: Option<&str>,
        f: Option<&str>,
        b: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let res = self
            .runtime
            .settings()
            .update_sidebar_inbox_prefs(g, s, f, b);
        if let Err(e) = res {
            self.push_toast(format!("Save inbox options failed: {e}"), true);
        }
        cx.notify();
    }

    pub fn reset_inbox_display_defaults(&mut self, cx: &mut Context<Self>) {
        let (g, s, f, _) = SidebarEnrichment::DEFAULT_INBOX_PREFS;
        self.set_inbox_display_option(Some(g), Some(s), Some(f), None, cx);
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

    /// Opens Settings directly on `section` (e.g. `Harnesses`, `Voice`, `Appearance`).
    pub fn open_settings_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.requested_settings_section = Some(section);
        self.settings_section_rev = self.settings_section_rev.wrapping_add(1);
        self.open_settings(cx);
    }

    pub fn open_onboarding(&mut self, cx: &mut Context<Self>) {
        self.overlay = Some(ActiveOverlay::Onboarding);
        cx.notify();
    }

    pub fn complete_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding_completed = true;
        let _ = self.runtime.settings().set_onboarding_completed(true);
        self.overlay.take_if(|o| *o == ActiveOverlay::Onboarding);
        cx.notify();
    }

    /// Opens Sage's integrated terminal (right-pane tab in Agent mode, bottom dock in Editor mode)
    /// and queues a command (e.g. `agy login` / `codex login`).
    pub fn run_command_in_terminal(
        &mut self,
        command: String,
        hint: String,
        cx: &mut Context<Self>,
    ) {
        self.pending_terminal_command = Some(PendingTerminalCommand {
            command: command.clone(),
            hint: hint.clone(),
        });
        self.overlay
            .take_if(|o| matches!(o, ActiveOverlay::SettingsModal | ActiveOverlay::Onboarding));
        let msg = if hint.trim().is_empty() {
            format!("Running `{command}` in Terminal…")
        } else {
            format!("Running `{command}` in Terminal. {hint}")
        };
        self.push_toast(msg, false);
        self.open_terminal_surface(cx);
    }

    /// Initiates interactive sign-in for `harness_id` (native ACP auth or integrated terminal login).
    pub fn start_harness_sign_in_async(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        let signed_in_hid = harness_id.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { rt.start_harness_sign_in(&harness_id) })
                .await;
            let _ = this.update(cx, |s, cx| match outcome {
                Ok(crate::runtime::HarnessSignInAction::Authenticated) => {
                    s.harness_signed_in_at
                        .insert(signed_in_hid, sage_core::time::now_millis());
                    s.push_toast("Signed in successfully.", false);
                    cx.notify();
                }
                Ok(crate::runtime::HarnessSignInAction::RunInTerminal { command, hint }) => {
                    s.run_command_in_terminal(command, hint, cx);
                }
                Err(err) => {
                    s.push_toast(err, true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Returns true if `harness_id` has demonstrably recovered authentication after `failed_at`
    /// (either via an interactive sign-in in this session or a later completed turn in any loaded chat).
    pub fn harness_auth_recovered_after(&self, harness_id: Option<&str>, failed_at: i64) -> bool {
        let Some(hid) = harness_id else {
            return false;
        };
        if self
            .harness_signed_in_at
            .get(hid)
            .is_some_and(|&ts| ts >= failed_at)
        {
            return true;
        }
        self.chat_pages.values().any(|loaded| {
            loaded.page.turns.as_slice().iter().any(|t| {
                t.state == sage_acp_protocol::lifecycle::TurnState::Completed
                    && t.terminal_at.unwrap_or(t.updated_at) > failed_at
                    && loaded
                        .page
                        .sessions
                        .as_slice()
                        .iter()
                        .find(|s| s.id == t.session_id)
                        .and_then(|s| {
                            crate::state::resolve_harness_id_for_binding(
                                &self.harnesses,
                                s.binding_id.as_str(),
                            )
                        })
                        .as_deref()
                        == Some(hid)
            })
        })
    }

    /// Starts or stops offline voice dictation for `chat_key`, deep-linking to Settings -> Voice
    /// if the Parakeet ONNX models are not downloaded yet.
    pub fn toggle_voice_dictation(&mut self, chat_key: String, cx: &mut Context<Self>) {
        self.start_or_toggle_voice_dictation(chat_key, cx);
    }

    /// Marks `chat_id` as read in SQLite so switching away from a viewed chat never leaves an unread dot.
    pub fn mark_chat_read(&mut self, _project_id: &str, chat_id: &str) {
        let mark = sage_workbench_store::ChatReadMark {
            chat_id: chat_id.to_owned(),
            read_through: sage_core::time::now_millis(),
        };
        let _ = sage_workbench_store::mark_read(
            self.runtime.database(),
            self.runtime.settings(),
            &mark,
        );
        self.rail_revision = self.rail_revision.wrapping_add(1);
    }

    /// Persists sidebar grouping, sorting, and display toggles (`Settings -> Chats`) to `settings.db`.
    pub fn persist_agent_rail_view(&self) {
        let view = sage_workbench_store::AgentRailView {
            organize: match self.sidebar_group_by {
                super::SidebarGroupBy::Project => sage_workbench_store::AgentRailOrganize::Project,
                super::SidebarGroupBy::Status => sage_workbench_store::AgentRailOrganize::Status,
                super::SidebarGroupBy::None => sage_workbench_store::AgentRailOrganize::List,
            },
            ordering: match self.sidebar_sort_by {
                super::SidebarSortBy::LastUpdated => {
                    sage_workbench_store::AgentRailOrdering::Recency
                }
                super::SidebarSortBy::Manual => sage_workbench_store::AgentRailOrdering::Manual,
            },
            show_subtitle: self.sidebar_show_subtitle,
            show_timestamps: self.sidebar_show_timestamps,
            show_status_badges: self.sidebar_show_badges,
            auto_pin: self.sidebar_auto_pin,
        };
        let _ = self.runtime.settings().set_agent_rail_view(view);
    }

    pub fn set_show_editor_status_bar(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_editor_status_bar = show;
        let mut map = std::collections::BTreeMap::new();
        map.insert("editor.statusBar".to_owned(), serde_json::Value::Bool(show));
        if let Ok(updated) = self.runtime.settings().set_editor_settings(&map) {
            self.editor_settings = updated;
            self.editor_settings_revision = self.editor_settings_revision.wrapping_add(1);
        }
        cx.notify();
    }

    /// Loads `artifacts.db` records off-thread for the active chat whenever
    /// `(project_id, chat_id, artifacts_revision)` changes so the Overview drawer and
    /// Artifacts pane share ONE state-owned catalog source (`X8`).
    pub fn sync_overview_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        let (Some(project_id), Some(chat_id)) = (
            self.active_project.as_ref().map(|p| p.id.clone()),
            self.active_chat_id.clone(),
        ) else {
            self.overview_artifacts = Default::default();
            return;
        };
        let rev = self.artifacts_revision;
        let key = (project_id.clone(), chat_id.clone(), rev);
        if self
            .overview_artifacts
            .db
            .as_ref()
            .is_some_and(|(p, c, r, _)| p == &project_id && c == &chat_id && *r == rev)
            || self.overview_artifacts.requested.as_ref() == Some(&key)
        {
            return;
        }
        self.overview_artifacts.requested = Some(key);
        let rt = self.runtime.clone();
        let (pid_bg, cid_bg) = (project_id.clone(), chat_id.clone());
        self.overview_artifacts.task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    crate::agent::artifact_surface::load_db_artifacts_and_annotations(
                        &rt, &pid_bg, &cid_bg,
                    )
                    .map(|(items, _)| items)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.overview_artifacts.task = None;
                if s.active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id)
                    && s.active_chat_id.as_deref() == Some(chat_id.as_str())
                    && let Some(items) = loaded
                {
                    s.overview_artifacts.db = Some((project_id, chat_id, rev, items));
                    cx.notify();
                }
            });
        }));
    }

    /// Single merged artifact catalog for the active chat (`X8`), combining state-owned
    /// `artifacts.db` records, active transcript turns, and any scanned older-page artifacts.
    pub fn active_chat_artifact_catalog(
        &self,
    ) -> Vec<crate::agent::artifact_surface::ChatArtifact> {
        let (pid, cid) = (
            self.active_project.as_ref().map(|p| p.id.as_str()),
            self.active_chat_id.as_deref(),
        );
        let db: &[crate::agent::artifact_surface::ChatArtifact] =
            match (pid, cid, self.overview_artifacts.db.as_ref()) {
                (Some(p), Some(c), Some((dp, dc, _, items))) if dp == p && dc == c => items,
                _ => &[],
            };
        let older: &[crate::agent::artifact_surface::ChatArtifact] =
            match (pid, cid, self.overview_artifacts.older.as_ref()) {
                (Some(p), Some(c), Some((op, oc, items))) if op == p && oc == c => items,
                _ => &[],
            };
        let loaded = cid.and_then(|id| self.chat_pages.get(id));
        crate::agent::artifact_surface::merge_chat_artifacts(
            db,
            loaded,
            &self.flattened_repo_changes(),
            older,
        )
    }

    pub fn is_project_private(&self, project_id: &str) -> bool {
        self.unscoped_chats.iter().any(|u| u.id == project_id)
    }

    pub fn is_active_project_private(&self) -> bool {
        self.active_project
            .as_ref()
            .is_some_and(|p| self.is_project_private(&p.id))
    }

    /// Flattens real Git changes across all roots of the active project (replaces dead `turn_changes`).
    pub fn flattened_repo_changes(&self) -> Vec<sage_domain::repository::FileChange> {
        self.repositories
            .roots
            .iter()
            .flat_map(|r| r.changes.iter().cloned())
            .collect()
    }

    /// Returns file edits strictly belonging to the active chat, enriched with live Git line stats.
    pub fn active_chat_edited_files(
        &self,
        last_turn_only: bool,
    ) -> Vec<sage_domain::repository::FileChange> {
        let Some(pid) = self.active_project.as_ref().map(|p| p.id.as_str()) else {
            return Vec::new();
        };
        let Some(loaded) = self
            .active_chat_id
            .as_deref()
            .and_then(|cid| self.chat_pages.get(cid))
        else {
            return Vec::new();
        };
        super::chat_edited_files(pid, loaded, last_turn_only, &self.flattened_repo_changes())
    }
}
