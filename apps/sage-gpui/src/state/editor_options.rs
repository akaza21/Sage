//! Editor options: the person's own, and those of the open project, which win.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Mutex;

use gpui::Context;
use sage_core::sync::lock;
use sage_workbench_store::{
    AgentPanelPreferences, AgentRailView, BrowserPreferences, DevicePreferences, EditorSettings,
    EditorValue, SettingsStore, SidebarEnrichment, SurfacePreferences, TranscriptDisplayPrefs,
    UiAppearance,
};
use serde_json::Value;

use crate::runtime::BackendRuntime;
use crate::theme::{apply_sage_theme_preset, sync_active_line_highlight};

use super::WorkbenchState;

const SIDE_BAR_LOCATION: &str = "workbench.sideBar.location";
const MAX_CACHED_PROJECT_SETTINGS: usize = 64;

type StartupPrefs = (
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
);

pub(super) fn startup_settings(runtime: &BackendRuntime) -> StartupPrefs {
    BackendRuntime::set_active_toast_runtime(runtime);
    BackendRuntime::register_settings_quit_flush(flush_pending_editor_writes);
    let (app_prefs, more_prefs, (editor, project_cache, done, planning), flags) =
        runtime.settings().startup_snapshot().unwrap_or_else(|_| {
            let dev = DevicePreferences::detected_default();
            (
                (
                    Default::default(),
                    dev,
                    Default::default(),
                    Default::default(),
                ),
                Default::default(),
                Default::default(),
                [true, false, false],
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

type PendingEditorWrite = (Option<String>, &'static str, Option<Value>);

static PENDING_EDITOR_WRITES: Mutex<VecDeque<PendingEditorWrite>> = Mutex::new(VecDeque::new());
static EDITOR_WRITE_LOCK: Mutex<()> = Mutex::new(());

fn persist_editor_write(
    settings: &SettingsStore,
    (pid, key, val): &PendingEditorWrite,
) -> sage_core::error::AppResult<()> {
    match (pid, val) {
        (None, Some(v)) => settings
            .set_editor_settings(&BTreeMap::from([((*key).to_owned(), v.clone())]))
            .map(drop),
        (None, None) => Ok(()),
        (Some(p), v) => settings.set_project_editor_setting(p, key, v.as_ref()),
    }
}

fn flush_pending_editor_writes(store: &SettingsStore) {
    let _guard = lock(&EDITOR_WRITE_LOCK);
    while let Some(next) = lock(&PENDING_EDITOR_WRITES).pop_front() {
        if let Err(err) = persist_editor_write(store, &next) {
            tracing::warn!(%err, key = next.1, "failed to flush editor setting on exit");
        }
    }
}

#[derive(Default)]
pub(crate) struct EditorSettingLayers {
    pub user: EditorSettings,
    pub project: EditorSettings,
    pub(super) project_cache: HashMap<String, EditorSettings>,
    write_in_flight: bool,
}

impl EditorSettingLayers {
    pub(super) fn from_startup(
        user: EditorSettings,
        mut project_cache: HashMap<String, EditorSettings>,
    ) -> Self {
        while project_cache.len() > MAX_CACHED_PROJECT_SETTINGS {
            if let Some(k) = project_cache.keys().next().cloned() {
                project_cache.remove(&k);
            }
        }
        Self {
            user,
            project: EditorSettings::new(),
            project_cache,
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
        let project = match self.active_repo_project().as_deref() {
            Some(id) => match self.editor_setting_layers.project_cache.get(id) {
                Some(cached) => cached.clone(),
                None => {
                    let loaded = self
                        .runtime
                        .settings()
                        .project_editor_settings(id)
                        .unwrap_or_default();
                    self.editor_setting_layers
                        .cache_project(id.to_owned(), loaded.clone());
                    loaded
                }
            },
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
    ) -> Option<(&'static str, EditorValue)> {
        match self.runtime.settings().admit_editor_setting(key, value) {
            Ok(admitted) => admitted,
            Err(err) => {
                self.push_toast(format!("Could not save the Editor setting: {err}"), true);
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
        let project = self.editor_setting_layers.project.clone();
        self.commit_editor_write(user, project, (None, static_key, Some(value)), cx);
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
        let user = self.editor_setting_layers.user.clone();
        self.commit_editor_write(
            user,
            project,
            (Some(project_id), write_key, value.cloned()),
            cx,
        );
    }

    fn commit_editor_write(
        &mut self,
        user: EditorSettings,
        project: EditorSettings,
        write: PendingEditorWrite,
        cx: &mut Context<Self>,
    ) {
        self.apply_editor_layers(user, project);
        self.watch_repo_changes();
        BackendRuntime::register_settings_quit_flush(flush_pending_editor_writes);
        {
            let mut pending = lock(&PENDING_EDITOR_WRITES);
            pending.retain(|p| p.0 != write.0 || p.1 != write.1);
            pending.push_back(write);
        }
        if !self.editor_setting_layers.write_in_flight {
            self.pump_editor_writes(cx);
        }
        cx.notify();
    }

    fn pump_editor_writes(&mut self, cx: &mut Context<Self>) {
        if lock(&PENDING_EDITOR_WRITES).is_empty() {
            self.editor_setting_layers.write_in_flight = false;
            return;
        }
        self.editor_setting_layers.write_in_flight = true;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let _guard = lock(&EDITOR_WRITE_LOCK);
                    let Some(next) = lock(&PENDING_EDITOR_WRITES).pop_front() else {
                        return Ok(());
                    };
                    let (active_pid, failed_key) = (next.0.clone(), next.1);
                    let settings = rt.settings();
                    persist_editor_write(settings, &next).map_err(|err| {
                        let user = settings.editor_settings().ok();
                        let proj = active_pid
                            .as_deref()
                            .and_then(|pid| settings.project_editor_settings(pid).ok());
                        (err.to_string(), user, proj, active_pid, failed_key)
                    })
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.editor_setting_layers.write_in_flight = false;
                if let Err((err, db_user, db_proj, pid, failed_key)) = result {
                    state.push_toast(format!("Could not save the Editor setting: {err}"), true);
                    if !lock(&PENDING_EDITOR_WRITES)
                        .iter()
                        .any(|p| p.0 == pid && p.1 == failed_key)
                    {
                        state.rollback_editor_key(pid, failed_key, db_user, db_proj);
                    }
                    cx.notify();
                }
                if !lock(&PENDING_EDITOR_WRITES).is_empty() {
                    state.pump_editor_writes(cx);
                }
            });
        })
        .detach();
    }

    fn rollback_editor_key(
        &mut self,
        pid: Option<String>,
        key: &'static str,
        db_user: Option<EditorSettings>,
        db_proj: Option<EditorSettings>,
    ) {
        let restore =
            |target: &mut EditorSettings, persisted: &EditorSettings| match persisted.get(key) {
                Some(val) => {
                    target.insert(key, val.clone());
                }
                None => {
                    target.remove(key);
                }
            };
        let (mut next_user, mut next_proj) = (
            self.editor_setting_layers.user.clone(),
            self.editor_setting_layers.project.clone(),
        );
        match (pid, db_user, db_proj) {
            (None, Some(persisted), _) => restore(&mut next_user, &persisted),
            (Some(pid), _, Some(persisted)) => {
                if let Some(cached) = self.editor_setting_layers.project_cache.get_mut(&pid) {
                    restore(cached, &persisted);
                }
                if self.active_repo_project().as_deref() == Some(pid.as_str()) {
                    restore(&mut next_proj, &persisted);
                }
            }
            _ => return,
        }
        self.apply_editor_layers(next_user, next_proj);
        self.watch_repo_changes();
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
        prefs: TranscriptDisplayPrefs,
        cx: &mut Context<Self>,
    ) {
        match self.runtime.settings().set_transcript_display_prefs(prefs) {
            Ok(saved) => self.transcript_display = saved,
            Err(err) => self.push_toast(
                format!("Could not save transcript display setting: {err}"),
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
}
