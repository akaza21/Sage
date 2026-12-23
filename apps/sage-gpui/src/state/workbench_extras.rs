//! Device preferences, theme preset switching, sidebar enrichment, provider quota state,
//! projectless New chat, linked PR cache, Image Lightbox, and Subagent transcript view.

use gpui::{Context, Window};
use sage_domain::repository::RootRepositoryStatus;
use sage_workbench_store::{
    EditorSettings, EditorValue, SidebarEnrichment, SurfacePreferences, UiTheme,
};

use crate::theme::{
    DarkThemePreset, SagePalette, apply_sage_theme_preset, sync_active_line_highlight,
};

use super::{
    ActiveOverlay, EditorRailTab, PendingTerminalCommand, SettingsSection, WorkbenchState,
};

const SIDE_BAR_LOCATION: &str = "workbench.sideBar.location";

pub(super) fn status_bar_enabled(settings: &EditorSettings) -> bool {
    !matches!(
        settings.get("editor.statusBar"),
        Some(EditorValue::Bool(false))
    )
}

impl WorkbenchState {
    pub fn sync_active_line_highlight(&self) -> bool {
        let choice = self.editor_settings.get("editor.highlightActiveLine");
        sync_active_line_highlight(choice != Some(&EditorValue::Bool(false)))
    }

    pub(crate) fn request_composer_focus(&mut self) {
        self.composer_focus_seq = self.composer_focus_seq.wrapping_add(1);
    }

    pub fn all_chat_containers(
        &self,
    ) -> impl Iterator<Item = &sage_domain::project::ProjectListItem> {
        self.projects.iter().chain(self.unscoped_chats.iter())
    }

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

    pub fn set_show_branches(&mut self, show: bool, cx: &mut Context<Self>) {
        self.sidebar_show_branches = show;
        self.save_inbox_prefs(None, Some(show), cx);
    }

    pub(crate) fn save_thread_order(&mut self, order: &str, cx: &mut Context<Self>) {
        self.save_inbox_prefs(Some(order), None, cx);
    }

    fn save_inbox_prefs(
        &mut self,
        order: Option<&str>,
        branches: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let settings = self.runtime.settings();
        if let Err(error) = settings.update_sidebar_inbox_prefs(None, order, None, branches) {
            self.push_toast(format!("Couldn't save this setting: {error}"), true);
        }
        cx.notify();
    }

    /// Opens Settings directly on `section` (e.g. `Harnesses`, `Voice`, `Appearance`).
    pub fn open_settings_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.requested_settings_section = Some(section);
        if section != SettingsSection::Browser {
            self.requested_browser_target = None;
        }
        self.settings_section_rev = self.settings_section_rev.wrapping_add(1);
        if section == SettingsSection::Editor {
            self.open_settings(cx);
        } else {
            self.open_settings_page(cx);
        }
    }

    /// Completes an optional tracked refresh progress toast with either success or error (`P2-6`).
    pub(super) fn finish_tracked_refresh_toast(
        &mut self,
        slot_id: Option<u64>,
        ok_msg: &str,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = slot_id {
            match error {
                Some(msg) => self.finish_progress_toast(id, msg, true, cx),
                None => self.finish_progress_toast(id, ok_msg, false, cx),
            }
        }
    }

    /// Opens Browser settings at a specific sub-destination (`P3-7`).
    pub fn open_browser_settings(
        &mut self,
        target: super::BrowserSettingsTarget,
        cx: &mut Context<Self>,
    ) {
        self.requested_browser_target = Some(target);
        self.open_settings_section(SettingsSection::Browser, cx);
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
        self.overlay.take_if(|o| *o == ActiveOverlay::Onboarding);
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
        self.async_refresh.threads.list.chat_changed(chat_id);
        self.rail_revision = self.rail_revision.wrapping_add(1);
    }

    pub fn mark_chat_unread(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        match self.runtime.settings().mark_chat_unread(chat_id) {
            Ok(_) => self.async_refresh.threads.list.chat_changed(chat_id),
            Err(err) => self.push_toast(format!("Mark unread failed: {err}"), true),
        }
        cx.notify();
    }

    pub fn persist_agent_rail_view(&self) {
        let settings = self.runtime.settings();
        let view = sage_workbench_store::AgentRailView {
            show_timestamps: self.sidebar_show_timestamps,
            show_status_badges: self.sidebar_show_badges,
            auto_pin: self.sidebar_auto_pin,
            ..settings.agent_rail_view().unwrap_or_default()
        };
        let _ = settings.set_agent_rail_view(view);
    }

    pub fn set_surface_prefs(&mut self, prefs: SurfacePreferences, cx: &mut Context<Self>) {
        match self.runtime.settings().set_surface_preferences(prefs) {
            Ok(()) => self.surface_prefs = prefs,
            Err(err) => {
                self.push_toast(format!("Could not save the Surface setting: {err}"), true);
            }
        }
        cx.notify();
    }

    pub fn set_show_editor_status_bar(&mut self, show: bool, cx: &mut Context<Self>) {
        self.save_editor_setting("editor.statusBar", show.into(), cx);
    }

    pub fn save_editor_setting(
        &mut self,
        key: &str,
        value: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let patch = std::collections::BTreeMap::from([(key.to_owned(), value)]);
        match self.runtime.settings().set_editor_settings(&patch) {
            Ok(updated) => {
                self.editor_settings = updated;
                self.editor_settings_revision = self.editor_settings_revision.wrapping_add(1);
                self.show_editor_status_bar = status_bar_enabled(&self.editor_settings);
                self.watch_repo_changes();
                if self.sync_active_line_highlight() {
                    apply_sage_theme_preset(self.theme, self.dark_preset, None, cx);
                }
            }
            Err(err) => self.push_toast(format!("Editor setting failed: {err}"), true),
        }
        cx.notify();
    }

    pub fn is_editor_option_on(&self, key: &str) -> bool {
        self.editor_settings.get(key) == Some(&EditorValue::Bool(true))
    }

    pub fn toggle_editor_option(&mut self, key: &str, cx: &mut Context<Self>) {
        self.save_editor_setting(key, (!self.is_editor_option_on(key)).into(), cx);
    }

    pub fn is_editor_side_bar_right(&self) -> bool {
        self.editor_settings.get(SIDE_BAR_LOCATION) == Some(&EditorValue::Text("right"))
    }

    pub fn move_editor_side_bar(&mut self, cx: &mut Context<Self>) {
        let to = if self.is_editor_side_bar_right() {
            "left"
        } else {
            "right"
        };
        self.save_editor_setting(SIDE_BAR_LOCATION, to.into(), cx);
    }

    pub fn show_editor_side_bar(&mut self, tab: EditorRailTab, cx: &mut Context<Self>) {
        self.editor_rail_tab = tab;
        self.sidebar_collapsed = false;
        cx.notify();
    }

    pub(crate) fn repository_in_front(&self) -> Option<&RootRepositoryStatus> {
        let roots = &self.repositories.roots;
        let file = self.active_editor_file().map(|(_, file)| &file.root_id);
        let of_file = roots.iter().find(|root| Some(&root.root_id) == file);
        of_file.or(roots.first())
    }

    pub(crate) fn branch_repository(&self) -> Option<String> {
        self.editor_folders.branch_repository.clone()
    }

    pub(crate) fn pick_branch(&mut self, root_id: String, cx: &mut Context<Self>) {
        self.editor_folders.branch_repository = Some(root_id);
        self.overlay = Some(ActiveOverlay::Branches);
        cx.notify();
    }

    pub(crate) fn pick_branch_in_front(&mut self, cx: &mut Context<Self>) {
        let root = self.repository_in_front();
        match root.filter(|root| root.state == "repository") {
            Some(root) => self.pick_branch(root.root_id.clone(), cx),
            None => self.show_editor_side_bar(EditorRailTab::Git, cx),
        }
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

    /// Returns `(resolved_turn_id, edited_files)` strictly scoped to `chat_id` and `filter`.
    pub fn chat_edited_files_for(
        &self,
        chat_id: &str,
        filter: super::ChatTurnFilter<'_>,
    ) -> (Option<String>, Vec<sage_domain::repository::FileChange>) {
        if self.active_project.is_none() {
            return (None, Vec::new());
        }
        let Some(loaded) = self.chat_pages.get(chat_id) else {
            return (None, Vec::new());
        };
        let (turn_id, entries) = super::chat_edited_files_for_filter(
            loaded.page.turns.as_slice(),
            filter,
            &self.flattened_repo_changes(),
            0,
        );
        (turn_id, entries.into_iter().map(|e| e.change).collect())
    }

    /// Returns file edits strictly belonging to the active chat, enriched with live Git line stats.
    pub fn active_chat_edited_files(
        &self,
        last_turn_only: bool,
    ) -> Vec<sage_domain::repository::FileChange> {
        let Some(cid) = self.active_chat_id.as_deref() else {
            return Vec::new();
        };
        let filter = if last_turn_only {
            super::ChatTurnFilter::LatestEditingTurn
        } else {
            super::ChatTurnFilter::AllTurns
        };
        self.chat_edited_files_for(cid, filter).1
    }
}
