//! Editor options: the person's own, and those of the open project, which win.

use std::collections::BTreeMap;

use gpui::Context;
use sage_core::error::AppResult;
use sage_workbench_store::{EditorSettings, EditorValue};
use serde_json::Value;

use crate::theme::{apply_sage_theme_preset, sync_active_line_highlight};

use super::WorkbenchState;

const SIDE_BAR_LOCATION: &str = "workbench.sideBar.location";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOption {
    Indentation,
    LineEnding,
    Encoding,
    Language,
}

#[derive(Default, PartialEq)]
pub(crate) struct EditorSettingLayers {
    pub user: EditorSettings,
    pub project: EditorSettings,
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
        let settings = self.runtime.settings();
        let read = || {
            let project = self.active_repo_project();
            let project = project.map(|id| settings.project_editor_settings(&id));
            AppResult::Ok(EditorSettingLayers {
                user: settings.editor_settings()?,
                project: project.transpose()?.unwrap_or_default(),
            })
        };
        match read() {
            Ok(layers) if layers != self.editor_setting_layers => {
                self.editor_settings.clone_from(&layers.user);
                self.editor_settings.extend(layers.project.clone());
                self.editor_setting_layers = layers;
                self.editor_settings_revision = self.editor_settings_revision.wrapping_add(1);
            }
            Ok(_) => {}
            Err(err) => self.push_toast(format!("Editor settings could not be read: {err}"), true),
        }
    }

    fn show_saved_editor_setting(&mut self, saved: AppResult<()>, cx: &mut Context<Self>) {
        match saved {
            Ok(()) => {
                self.load_editor_settings();
                self.watch_repo_changes();
            }
            Err(err) => self.push_toast(format!("Editor setting failed: {err}"), true),
        }
        cx.notify();
    }

    /// Saves where the option has its value now: in the project if it has one of its own.
    pub fn save_editor_setting(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        if self.editor_setting_layers.project.contains_key(key) {
            self.save_project_editor_setting(key, Some(&value), cx);
        } else {
            self.save_user_editor_setting(key, value, cx);
        }
    }

    pub fn save_user_editor_setting(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        let patch = BTreeMap::from([(key.to_owned(), value)]);
        let saved = self.runtime.settings().set_editor_settings(&patch);
        self.show_saved_editor_setting(saved.map(drop), cx);
    }

    pub fn save_project_editor_setting(
        &mut self,
        key: &str,
        value: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self.active_repo_project() {
            let settings = self.runtime.settings();
            let saved = settings.set_project_editor_setting(&project, key, value);
            self.show_saved_editor_setting(saved, cx);
        }
    }

    pub fn is_editor_option_on(&self, key: &str) -> bool {
        self.editor_settings.get(key) == Some(&EditorValue::Bool(true))
    }

    pub(crate) fn editor_option_in(&self, project_id: &str, key: &str) -> Option<EditorValue> {
        if self.active_repo_project().as_deref() == Some(project_id) {
            return self.editor_settings.get(key).cloned();
        }
        let settings = self.runtime.settings().editor_settings_in(project_id);
        settings.ok()?.remove(key)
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
}
