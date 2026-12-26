//! Editor options: the person's own, and those of the open project, which win.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use gpui::Context;
use sage_workbench_store::{
    AgentPanelPreferences, AgentRailView, BrowserPreferences, DevicePreferences, EditorSettings,
    EditorValue, ProjectRegistryStore as _, SidebarEnrichment, SurfacePreferences,
    TranscriptDisplayPrefs, UiAppearance,
};
use serde_json::Value;

use crate::runtime::BackendRuntime;
use crate::theme::{apply_sage_theme_preset, sync_active_line_highlight};

use super::WorkbenchState;

const SIDE_BAR_LOCATION: &str = "workbench.sideBar.location";
const MAX_CACHED_PROJECT_SETTINGS: usize = 64;

#[expect(
    clippy::type_complexity,
    reason = "Matches SettingsStore::startup_snapshot without introducing extra wrapper types"
)]
pub(super) fn startup_settings(
    runtime: &BackendRuntime,
) -> (
    (
        UiAppearance,
        DevicePreferences,
        SidebarEnrichment,
        AgentRailView,
    ),
    (
        BrowserPreferences,
        AgentPanelPreferences,
        SurfacePreferences,
        TranscriptDisplayPrefs,
    ),
    (
        EditorSettings,
        EditorSettingLayers,
        HashSet<String>,
        HashSet<String>,
    ),
    [bool; 3],
) {
    let (app_prefs, more_prefs, (editor, project_cache, done, planning), flags) =
        runtime.settings().startup_snapshot().unwrap_or_else(|_| {
            (
                (
                    UiAppearance::default(),
                    DevicePreferences::detected_default(),
                    SidebarEnrichment::default(),
                    AgentRailView::default(),
                ),
                Default::default(),
                Default::default(),
                [true, true, false],
            )
        });
    crate::browser::sync_download_preferences(&more_prefs.0);
    let layers = EditorSettingLayers::from_startup(editor.clone(), project_cache);
    (
        app_prefs,
        more_prefs,
        (editor, layers, done, planning),
        flags,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOption {
    Indentation,
    LineEnding,
    Encoding,
    Language,
}

#[derive(Clone)]
pub(super) struct PendingEditorWrite {
    project_id: Option<String>,
    key: &'static str,
    value: Option<Value>,
}

#[derive(Default)]
pub(crate) struct EditorSettingLayers {
    pub user: EditorSettings,
    pub project: EditorSettings,
    pub(super) project_cache: HashMap<String, EditorSettings>,
    persist_gen: u64,
    pending_writes: VecDeque<PendingEditorWrite>,
    write_in_flight: bool,
}

impl EditorSettingLayers {
    pub(super) fn from_startup(
        user: EditorSettings,
        mut project_cache: HashMap<String, EditorSettings>,
    ) -> Self {
        if project_cache.len() > MAX_CACHED_PROJECT_SETTINGS {
            let excess = project_cache.len() - MAX_CACHED_PROJECT_SETTINGS;
            let keys: Vec<String> = project_cache.keys().take(excess).cloned().collect();
            for key in keys {
                project_cache.remove(&key);
            }
        }
        Self {
            user,
            project: EditorSettings::new(),
            project_cache,
            persist_gen: 0,
            pending_writes: VecDeque::new(),
            write_in_flight: false,
        }
    }

    fn cache_project(&mut self, project_id: String, settings: EditorSettings) {
        if !self.project_cache.contains_key(&project_id)
            && self.project_cache.len() >= MAX_CACHED_PROJECT_SETTINGS
            && let Some(evict) = self.project_cache.keys().next().cloned()
        {
            self.project_cache.remove(&evict);
        }
        self.project_cache.insert(project_id, settings);
    }
}

impl WorkbenchState {
    pub fn sync_active_line_highlight(&self) -> bool {
        sync_active_line_highlight(self.is_editor_option_on("editor.highlightActiveLine"))
    }

    pub(crate) fn show_active_line_highlight(&self, cx: &mut Context<Self>) {
        if self.sync_active_line_highlight() {
            apply_sage_theme_preset(self.theme, self.dark_preset, None, cx);
        }
    }

    pub(super) fn load_editor_settings(&mut self) {
        let project_id = self.active_repo_project();
        let project = match project_id.as_deref() {
            Some(id) => {
                if let Some(cached) = self.editor_setting_layers.project_cache.get(id) {
                    cached.clone()
                } else {
                    let loaded = self
                        .runtime
                        .settings()
                        .project_editor_settings(id)
                        .unwrap_or_default();
                    self.editor_setting_layers
                        .cache_project(id.to_owned(), loaded.clone());
                    loaded
                }
            }
            None => EditorSettings::new(),
        };
        self.apply_editor_layers(self.editor_setting_layers.user.clone(), project);
    }

    fn apply_editor_layers(&mut self, user: EditorSettings, project: EditorSettings) {
        let mut merged = user.clone();
        merged.extend(project.clone());
        if merged != self.editor_settings
            || user != self.editor_setting_layers.user
            || project != self.editor_setting_layers.project
        {
            self.editor_settings = merged;
            self.editor_setting_layers.user = user;
            self.editor_setting_layers.project = project;
            self.editor_settings_revision = self.editor_settings_revision.wrapping_add(1);
        }
    }

    /// Saves where the option has its value now: in the project if it has one of its own.
    pub fn save_editor_setting(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        if self.editor_setting_layers.project.contains_key(key) {
            self.save_project_editor_setting(key, Some(&value), cx);
        } else {
            self.save_user_editor_setting(key, value, cx);
        }
    }

    fn admit_or_toast(
        &mut self,
        key: &str,
        value: &Value,
        cx: &mut Context<Self>,
    ) -> Option<(&'static str, sage_workbench_store::EditorValue)> {
        match self.runtime.settings().admit_editor_setting(key, value) {
            Ok(admitted) => admitted,
            Err(err) => {
                self.push_toast(format!("Editor setting failed: {err}"), true);
                cx.notify();
                None
            }
        }
    }

    pub fn save_user_editor_setting(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        let Some((static_key, editor_value)) = self.admit_or_toast(key, &value, cx) else {
            return;
        };
        let mut user = self.editor_setting_layers.user.clone();
        user.insert(static_key, editor_value);
        self.apply_editor_layers(user, self.editor_setting_layers.project.clone());
        self.watch_repo_changes();
        self.enqueue_editor_write(None, static_key, Some(value), cx);
        cx.notify();
    }

    pub fn save_project_editor_setting(
        &mut self,
        key: &str,
        value: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.active_repo_project() else {
            return;
        };
        let mut project = self.editor_setting_layers.project.clone();
        let write_key = match value {
            Some(raw) => {
                let Some((static_key, editor_value)) = self.admit_or_toast(key, raw, cx) else {
                    return;
                };
                project.insert(static_key, editor_value);
                static_key
            }
            None => match project.remove_entry(key) {
                Some((removed_key, _)) => removed_key,
                None => return,
            },
        };
        self.editor_setting_layers
            .cache_project(project_id.clone(), project.clone());
        self.apply_editor_layers(self.editor_setting_layers.user.clone(), project);
        self.watch_repo_changes();
        self.enqueue_editor_write(Some(project_id), write_key, value.cloned(), cx);
        cx.notify();
    }

    fn enqueue_editor_write(
        &mut self,
        project_id: Option<String>,
        key: &'static str,
        value: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let layers = &mut self.editor_setting_layers;
        layers.persist_gen = layers.persist_gen.wrapping_add(1);
        layers
            .pending_writes
            .retain(|p| p.project_id != project_id || p.key != key);
        layers.pending_writes.push_back(PendingEditorWrite {
            project_id,
            key,
            value,
        });
        if !layers.write_in_flight {
            self.pump_editor_writes(cx);
        }
    }

    fn pump_editor_writes(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.editor_setting_layers.pending_writes.pop_front() else {
            self.editor_setting_layers.write_in_flight = false;
            return;
        };
        self.editor_setting_layers.write_in_flight = true;
        let generation = self.editor_setting_layers.persist_gen;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let active_pid = next.project_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let settings = rt.settings();
                    let saved = match (&next.project_id, &next.value) {
                        (None, Some(val)) => settings
                            .set_editor_settings(&BTreeMap::from([(
                                next.key.to_owned(),
                                val.clone(),
                            )]))
                            .map(drop),
                        (None, None) => Ok(()),
                        (Some(pid), val) => {
                            settings.set_project_editor_setting(pid, next.key, val.as_ref())
                        }
                    };
                    saved.map_err(|err| {
                        let user = settings.editor_settings().ok();
                        let proj = active_pid
                            .as_deref()
                            .and_then(|pid| settings.project_editor_settings(pid).ok());
                        (err.to_string(), user, proj, active_pid)
                    })
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.editor_setting_layers.write_in_flight = false;
                if let Err((err, user, proj, pid)) = result {
                    state.push_toast(format!("Editor setting failed: {err}"), true);
                    if state.editor_setting_layers.persist_gen == generation
                        && state.editor_setting_layers.pending_writes.is_empty()
                        && let Some(user) = user
                    {
                        if let (Some(pid), Some(proj)) = (&pid, &proj) {
                            state
                                .editor_setting_layers
                                .cache_project(pid.clone(), proj.clone());
                        }
                        let next_proj = if state.active_repo_project() == pid {
                            proj.unwrap_or_default()
                        } else {
                            state.editor_setting_layers.project.clone()
                        };
                        state.apply_editor_layers(user, next_proj);
                        state.watch_repo_changes();
                    }
                    cx.notify();
                }
                if !state.editor_setting_layers.pending_writes.is_empty() {
                    state.pump_editor_writes(cx);
                }
            });
        })
        .detach();
    }

    pub fn is_editor_option_on(&self, key: &str) -> bool {
        self.editor_settings.get(key) == Some(&EditorValue::Bool(true))
    }

    pub(crate) fn editor_option_in(&self, project_id: &str, key: &str) -> Option<EditorValue> {
        if self.active_repo_project().as_deref() == Some(project_id) {
            return self.editor_settings.get(key).cloned();
        }
        self.editor_setting_layers
            .project_cache
            .get(project_id)
            .and_then(|proj| proj.get(key))
            .or_else(|| self.editor_setting_layers.user.get(key))
            .cloned()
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

    pub fn set_transcript_display(
        &mut self,
        prefs: sage_workbench_store::TranscriptDisplayPrefs,
        cx: &mut Context<Self>,
    ) {
        match self.runtime.settings().set_transcript_display_prefs(prefs) {
            Ok(saved) => self.transcript_display = saved,
            Err(err) => self.push_toast(
                format!("Failed to save transcript display setting: {err}"),
                true,
            ),
        }
        cx.notify();
    }

    pub fn set_harness_enabled(
        &mut self,
        harness_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> sage_core::error::AppResult<Vec<String>> {
        let disabled = self
            .runtime
            .settings()
            .set_harness_enabled(harness_id, enabled)?;
        self.disabled_harnesses = disabled.clone();
        cx.notify();
        Ok(disabled)
    }

    pub(super) fn reload_bootstrap_async(
        &mut self,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.bootstrap() })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.project_switch_gen != generation {
                    return;
                }
                match res {
                    Ok(snap) => state.apply_bootstrap_snapshot_with_cx(snap, preferred_chat_id, cx),
                    Err(err) => state.apply_bootstrap_error(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_bootstrap_error(&mut self, err: sage_core::error::AppError) {
        self.bootstrap_error = Some(err.to_string());
        self.bootstrap_loaded = true;
        if let Ok(projects) = self.runtime.database().project_list() {
            self.projects = projects;
            self.rail_revision = self.rail_revision.wrapping_add(1);
        }
    }
}
