//! Initial persisted workbench preferences loaded once on `WorkbenchState::new`.

use std::collections::{HashMap, HashSet};

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

pub(in crate::state) struct InitialPrefs {
    pub dark_preset: crate::theme::DarkThemePreset,
    pub appearance: sage_workbench_store::UiAppearance,
    pub provider_usage: Option<sage_db::provider_usage::ProviderUsageSummary>,
    pub device_prefs: sage_workbench_store::DevicePreferences,
    pub sidebar_enrichment: sage_workbench_store::SidebarEnrichment,
    pub done_chat_ids: HashSet<String>,
    pub composer_plan_modes: HashMap<String, bool>,
    pub layout: crate::state::layout::InitialLayout,
    pub sidebar_show_branches: bool,
    pub rail_view: sage_workbench_store::AgentRailView,
    pub keep_in_tray: bool,
    pub starred_models: HashSet<String>,
    pub harness_models_cache: Vec<(String, Vec<sage_domain::harness::ModelOption>)>,
    pub browser_prefs: sage_workbench_store::BrowserPreferences,
    pub agent_panel_prefs: sage_workbench_store::AgentPanelPreferences,
    pub surface_prefs: sage_workbench_store::SurfacePreferences,
    pub transcript_display: sage_workbench_store::TranscriptDisplayPrefs,
    pub editor_settings: sage_workbench_store::EditorSettings,
    pub editor_setting_layers: crate::state::editor_options::EditorSettingLayers,
    pub onboarding_completed: bool,
    pub right_pane_tabs: HashMap<String, sage_workbench_store::RightPaneTabs>,
}

impl InitialPrefs {
    pub(in crate::state) fn load(runtime: &BackendRuntime) -> Self {
        let (app_prefs, more_prefs, editor_init, flags) =
            crate::state::editor_options::startup_settings(runtime);
        let (appearance, device_prefs, sidebar_enrichment, rail_view) = app_prefs;
        let (browser_prefs, agent_panel_prefs, surface_prefs, transcript_display) = more_prefs;
        let (editor_settings, editor_setting_layers, done_chat_ids, planning) = editor_init;
        let [sidebar_show_branches, keep_in_tray, onboarding_completed] = flags;
        crate::theme::sync_appearance_tokens(&appearance);
        let dark_preset =
            crate::theme::DarkThemePreset::from_preset_str(&appearance.dark_theme.preset);
        let (starred_models, harness_models_cache) = WorkbenchState::load_persisted_models(runtime);
        Self {
            dark_preset,
            provider_usage: runtime.provider_usage(),
            device_prefs,
            sidebar_enrichment,
            done_chat_ids,
            composer_plan_modes: planning.into_iter().map(|c| (c, true)).collect(),
            layout: WorkbenchState::load_initial_layout(runtime),
            sidebar_show_branches,
            rail_view,
            keep_in_tray,
            starred_models,
            harness_models_cache,
            browser_prefs,
            agent_panel_prefs,
            surface_prefs,
            transcript_display,
            editor_settings,
            editor_setting_layers,
            right_pane_tabs: (runtime.settings().right_pane_tabs())
                .unwrap_or_default()
                .into_iter()
                .collect(),
            onboarding_completed,
            appearance,
        }
    }
}
