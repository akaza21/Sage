//! Initial persisted workbench preferences loaded once on `WorkbenchState::new`.

use std::collections::{HashMap, HashSet};

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

pub(in crate::state) struct InitialPrefs {
    pub dark_preset: crate::theme::DarkThemePreset,
    pub appearance: sage_workbench_store::UiAppearance,
    pub provider_usage: Option<sage_acp_service::ProviderUsageSummaryDto>,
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
    pub onboarding_completed: bool,
}

impl InitialPrefs {
    pub(in crate::state) fn load(runtime: &BackendRuntime) -> Self {
        let settings = runtime.settings();
        let appearance = settings.ui_appearance().unwrap_or_default();
        let dark_preset =
            crate::theme::DarkThemePreset::from_preset_str(&appearance.dark_theme.preset);
        let planning = settings.planning_chat_ids().unwrap_or_default();
        let (.., sidebar_show_branches) = settings
            .sidebar_inbox_prefs()
            .unwrap_or(sage_workbench_store::SidebarEnrichment::DEFAULT_INBOX_PREFS);
        let (starred_models, harness_models_cache) = WorkbenchState::load_persisted_models(runtime);
        let browser_prefs = settings.browser_preferences().unwrap_or_default();
        crate::browser::sync_download_preferences(&browser_prefs);
        Self {
            dark_preset,
            provider_usage: runtime.provider_usage(),
            device_prefs: runtime.device_preferences(),
            sidebar_enrichment: runtime.sidebar_enrichment(),
            done_chat_ids: runtime.done_chat_ids(),
            composer_plan_modes: planning.into_iter().map(|c| (c, true)).collect(),
            layout: WorkbenchState::load_initial_layout(runtime),
            sidebar_show_branches,
            rail_view: settings.agent_rail_view().unwrap_or_default(),
            keep_in_tray: runtime.keep_in_tray(),
            starred_models,
            harness_models_cache,
            browser_prefs,
            agent_panel_prefs: settings.agent_panel_preferences().unwrap_or_default(),
            surface_prefs: settings.surface_preferences().unwrap_or_default(),
            transcript_display: settings.transcript_display_prefs().unwrap_or_default(),
            editor_settings: settings.editor_settings().unwrap_or_default(),
            onboarding_completed: settings.onboarding_completed().unwrap_or(false),
            appearance,
        }
    }
}
