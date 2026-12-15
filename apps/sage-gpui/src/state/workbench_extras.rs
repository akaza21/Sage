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
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { rt.start_harness_sign_in(&harness_id) })
                .await;
            let _ = this.update(cx, |s, cx| match outcome {
                Ok(crate::runtime::HarnessSignInAction::Authenticated) => {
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

    /// Opens a fresh independent browser tab in the Agent right pane (`B1`).
    /// Enforces `MAX_BROWSER_TABS` (6) by refusing the 7th tab with a visible toast so no open
    /// tab's URL or session state is silently discarded.
    pub fn open_new_browser_tab(
        &mut self,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.browser_tabs.len() >= super::MAX_BROWSER_TABS {
            self.push_toast(
                format!(
                    "Maximum {} browser tabs open. Close a tab to open another.",
                    super::MAX_BROWSER_TABS
                ),
                false,
            );
            cx.notify();
            return None;
        }
        let id = self.next_browser_tab_id.max(1);
        self.next_browser_tab_id = id.saturating_add(1);
        self.browser_tabs.push(super::BrowserTabMeta {
            id,
            url: url.clone(),
            title: None,
            sleeping: false,
        });
        if let Some(u) = url {
            if self.pending_browser_navs.len() >= super::MAX_BROWSER_TABS {
                self.pending_browser_navs.remove(0);
            }
            self.pending_browser_navs.push((id, u));
        }
        self.open_right_pane_lens(super::RightPaneLens::Browser(id), cx);
        Some(id)
    }

    pub fn browser_tab_meta(&self, id: u64) -> Option<&super::BrowserTabMeta> {
        self.browser_tabs.iter().find(|t| t.id == id)
    }

    pub fn update_browser_tab_meta(
        &mut self,
        id: u64,
        url: Option<String>,
        title: Option<String>,
        sleeping: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(meta) = self.browser_tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let mut changed = false;
        if let Some(u) = url
            && meta.url.as_deref() != Some(u.as_str())
        {
            meta.url = Some(u);
            changed = true;
        }
        if let Some(t) = title
            && !t.trim().is_empty()
            && meta.title.as_deref() != Some(t.as_str())
        {
            meta.title = Some(t);
            changed = true;
        }
        if let Some(sl) = sleeping
            && meta.sleeping != sl
        {
            meta.sleeping = sl;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }
}
