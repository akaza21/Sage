//! Unified Sage Settings view shared by Editor's `Settings` tab and Agent's `SettingsModal`.

mod actions;
mod appearance_actions;
mod browser;
mod browser_data;
mod browser_downloads;
mod browser_history;
mod browser_history_group;
mod browser_ops;
mod chats_page;
mod chats_titles;
mod chats_transcript;
mod curated_themes;
mod custom_acp;
mod data_ops;
mod data_page;
mod general_pages;
mod harness_actions;
mod harness_card;
mod harness_drawer;
mod harness_readiness;
mod harness_strip;
mod harnesses;
mod init;
mod nav;
pub(crate) mod onboarding_chrome;
mod onboarding_flow;
pub(crate) mod onboarding_theme_card;
pub(crate) mod onboarding_ui;
mod passwords;
mod passwords_rows;
mod probes;
mod resources;
mod sections;
mod shortcuts;
mod ui;
mod ui_metrics;
mod voice;

pub use self::actions::{is_settings_visible, should_poll_resources};
pub use self::curated_themes::{
    CURATED_THEMES, CuratedTheme, active_curated_theme_id, curated_theme_by_id,
};
pub use self::harness_actions::{join_multiline_args, parse_multiline_args};
pub use self::harness_readiness::{
    HarnessAuthDisplay, HarnessCardState, HarnessReadinessGroup, HarnessSummaryCounts,
    ModelMenuEmptyState, card_status_summary, classify_harness_auth, classify_harness_readiness,
    default_selector_harnesses, format_unavailable_reason, harness_has_live_quota,
    is_default_eligible, is_harness_visible_in_settings, readiness_group,
    resolve_displayed_default_harness_id, summarize_harnesses, visible_harnesses_grouped,
};

/// Responsive `(width, height)` for the centered Agent-mode Settings modal at any viewport size.
pub fn settings_modal_dimensions(viewport_width: f32, viewport_height: f32) -> (f32, f32) {
    let width = (viewport_width * 0.78).round().clamp(760.0, 1120.0);
    let height = (viewport_height * 0.84).round().clamp(560.0, 920.0);
    (width, height)
}
pub use self::onboarding_flow::OnboardingStep;
pub use self::probes::RESOURCES_AUTO_POLL_INTERVAL_SECS;
pub use self::resources::{format_cpu_percent, format_process_count};
pub use self::shortcuts::{
    BROWSER_SHORTCUTS, EDITOR_SHORTCUTS, TERMINAL_SHORTCUTS, WORKBENCH_SHORTCUTS,
};

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    h_flex,
    input::{InputState, TextareaState},
    scroll::Scrollbar,
    v_flex,
};
use sage_acp_core::{CustomAcpAgent, TitlePreferences};
use sage_browser::PasswordsOverview;
use sage_domain::harness::ModelOption;
use sage_resource_monitor::ResourceSnapshot;
use sage_voice::VoiceInputDevice;
use sage_workbench_store::{
    ArtifactPreferences, BrowserPreferences, EditorSettings, HarnessOverride,
    NotificationPreference, PinnedAppRecord, TranscriptDisplayPrefs, UiAppearance,
    VoicePreferences,
};

use self::actions::HarnessSignatureKey;
use self::init::{InitialSettingsSnapshot, SettingsInputs, render_section_body};
use self::nav::{ALL_SECTIONS, SettingsSection, render_settings_nav_rail, section_matches_query};
use self::voice::VoiceRuntimeStatus;
use crate::runtime::{ExternalCliStatus, ExternalVaultProvider, VerifiedHarnessBinary};
use crate::state::{ActiveOverlay, WorkbenchState};

/// Interactive Settings view rendered inside Editor's `Settings` tab or Agent's `SettingsModal`.
pub struct SettingsView {
    pub state: Entity<WorkbenchState>,
    active_section: SettingsSection,
    pub(super) was_visible: bool,
    pub(super) last_settings_section_rev: u64,
    pub(super) last_pinned_apps_rev: u64,
    pub(super) last_voice_status_rev: u64,
    search_input: Entity<InputState>,
    pub(super) device_name_input: Entity<InputState>,
    pub(super) profile_dir: String,
    pub(super) harness_models: Vec<ModelOption>,
    pub(super) harness_models_for: Option<String>,
    pub(super) harness_signature: Vec<HarnessSignatureKey>,
    pub(super) harness_models_loaded: bool,
    pub(super) harness_models_loading: bool,
    pub(super) rediscovering_harnesses: bool,
    pub(super) configured_default_harness_id: Option<String>,
    pub(super) configured_default_model_id: Option<String>,
    pub(super) configured_default_effort: Option<String>,
    pub(super) section_scroll: gpui::ScrollHandle,
    pub(super) harness_update_check: bool,
    pub(super) models_seq: u64,
    pub(super) harness_overrides: Vec<HarnessOverride>,
    pub(super) expanded_harness_id: Option<String>,
    pub(super) harness_bin_input: Entity<InputState>,
    pub(super) harness_cfg_input: Entity<InputState>,
    pub(super) harness_verifying: bool,
    pub(super) harness_verify_result: Option<Result<VerifiedHarnessBinary, String>>,
    pub(super) harness_cfg_error: Option<String>,
    pub(super) verify_seq: u64,
    pub(super) verify_task: Option<Task<()>>,
    pub(super) custom_acp_agents: Vec<CustomAcpAgent>,
    pub(super) custom_acp_form_open: bool,
    pub(super) editing_custom_acp_id: Option<String>,
    pub(super) custom_acp_busy: bool,
    pub(super) custom_acp_task: Option<Task<()>>,
    pub(super) custom_acp_name_input: Entity<InputState>,
    pub(super) custom_acp_exe_input: Entity<InputState>,
    pub(super) custom_acp_args_input: Entity<TextareaState>,
    pub(super) custom_acp_env_input: Entity<InputState>,
    pub(super) ui_appearance: UiAppearance,
    pub(super) theme_grid_cols: u16,
    pub(super) editor_settings: EditorSettings,
    pub(super) title_prefs: TitlePreferences,
    pub(super) title_model_harness_id: Option<String>,
    pub(super) notification_pref: NotificationPreference,
    pub(super) artifact_prefs: ArtifactPreferences,
    pub(super) transcript_display: TranscriptDisplayPrefs,
    pub(super) resource_snapshot: Option<ResourceSnapshot>,
    pub(super) active_terminals: usize,
    pub(super) resources_loading: bool,
    pub(super) resource_poll_gen: u64,
    pub(super) browser_prefs: BrowserPreferences,
    browser_data: browser_data::BrowserDataState,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) pinned_project_id: Option<String>,
    pub(super) pinned_apps_loaded: bool,
    pub(super) pinned_apps_loading: bool,
    pub(super) confirm_delete_pinned: Option<String>,
    pub(super) editing_pinned_app_id: Option<String>,
    pub(super) stale_cutoff_days: i64,
    pub(super) stale_preview_count: Option<u64>,
    pub(super) stale_busy: bool,
    pub(super) stale_task: Option<Task<()>>,
    pub(super) archived_scope: Option<String>,
    pub(super) archived_page: usize,
    pub(super) confirm_delete_archived: Option<(String, String)>,
    pub(super) archived_busy: bool,
    pub(super) archived_task: Option<Task<()>>,
    pub(super) voice_prefs: VoicePreferences,
    pub(in crate::settings) voice_probe: Option<VoiceRuntimeStatus>,
    pub(super) voice_devices: Vec<VoiceInputDevice>,
    pub(super) voice_loading: bool,
    pub(super) password_search_input: Entity<InputState>,
    pub(super) vault_provider: ExternalVaultProvider,
    pub(super) cli_statuses: Vec<ExternalCliStatus>,
    pub(super) passwords_overview: Option<PasswordsOverview>,
    pub(super) passwords_loading: bool,
    pub(super) passwords_importing: bool,
    pub(super) passwords_op_busy: bool,
    pub(super) passwords_error: Option<String>,
    pub(super) passwords_can_delete_csv: bool,
    pub(super) confirm_delete_credential: Option<String>,
    pub(super) confirm_delete_all_passwords: bool,
    pub(super) passwords_seq: u64,
    pub(super) models_task: Option<Task<()>>,
    pub(super) resource_task: Option<Task<()>>,
    pub(super) resource_poll_task: Option<Task<()>>,
    pub(super) pinned_apps_task: Option<Task<()>>,
    pub(super) voice_task: Option<Task<()>>,
    pub(super) passwords_load_task: Option<Task<()>>,
    pub(super) passwords_import_task: Option<Task<()>>,
    pub(super) passwords_op_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (snap, init_theme, init_preset) = {
            let s = state.read(cx);
            (InitialSettingsSnapshot::load(s), s.theme, s.dark_preset)
        };
        crate::theme::sync_appearance_tokens(&snap.ui_appearance);
        crate::ui::apply_reduced_motion(snap.ui_appearance.reduced_motion, cx);
        crate::theme::apply_sage_theme_preset(init_theme, init_preset, Some(window), cx);
        let inputs = SettingsInputs::new(&snap.device_name, window, cx);
        let browser_data = browser_data::BrowserDataState::new(window, cx);
        let mut subscriptions =
            self::init::build_settings_subscriptions(&state, &inputs, window, cx);
        subscriptions.push(cx.subscribe_in(
            &browser_data.history_search_input,
            window,
            |this, _, ev: &gpui_component::input::InputEvent, _, cx| {
                if matches!(ev, gpui_component::input::InputEvent::Change)
                    && this.active_section == SettingsSection::Browser
                {
                    this.refresh_browser_history(cx);
                }
            },
        ));
        let SettingsInputs {
            search_input,
            device_name_input,
            password_search_input,
            harness_bin_input,
            harness_cfg_input,
            custom_acp_name_input,
            custom_acp_exe_input,
            custom_acp_args_input,
            custom_acp_env_input,
        } = inputs;

        let mut view = Self {
            state,
            active_section: snap.section,
            was_visible: snap.visible,
            last_settings_section_rev: snap.section_rev,
            last_pinned_apps_rev: snap.pinned_rev,
            last_voice_status_rev: snap.voice_rev,
            search_input,
            device_name_input,
            profile_dir: snap.profile_dir,
            harness_models: Vec::new(),
            harness_models_for: None,
            harness_signature: Vec::new(),
            harness_models_loaded: false,
            harness_models_loading: false,
            rediscovering_harnesses: false,
            configured_default_harness_id: snap.configured_default_harness_id,
            configured_default_model_id: snap.configured_default_model_id,
            configured_default_effort: snap.configured_default_effort,
            section_scroll: gpui::ScrollHandle::new(),
            harness_update_check: snap.harness_update_check,
            models_seq: 0,
            harness_overrides: snap.harness_overrides,
            expanded_harness_id: None,
            harness_bin_input,
            harness_cfg_input,
            harness_verifying: false,
            harness_verify_result: None,
            harness_cfg_error: None,
            verify_seq: 0,
            verify_task: None,
            custom_acp_agents: snap.custom_acp_agents,
            custom_acp_form_open: false,
            editing_custom_acp_id: None,
            custom_acp_busy: false,
            custom_acp_task: None,
            custom_acp_name_input,
            custom_acp_exe_input,
            custom_acp_args_input,
            custom_acp_env_input,
            ui_appearance: snap.ui_appearance,
            theme_grid_cols: 3,
            editor_settings: snap.editor_settings,
            title_prefs: snap.title_prefs,
            title_model_harness_id: None,
            notification_pref: snap.notification_pref,
            artifact_prefs: snap.artifact_prefs,
            transcript_display: snap.transcript_display,
            resource_snapshot: None,
            active_terminals: 0,
            resources_loading: false,
            resource_poll_gen: 0,
            browser_prefs: snap.browser_prefs,
            browser_data,
            pinned_apps: Vec::new(),
            pinned_project_id: None,
            pinned_apps_loaded: false,
            pinned_apps_loading: false,
            confirm_delete_pinned: None,
            editing_pinned_app_id: None,
            stale_cutoff_days: 90,
            stale_preview_count: None,
            stale_busy: false,
            stale_task: None,
            archived_scope: None,
            archived_page: 0,
            confirm_delete_archived: None,
            archived_busy: false,
            archived_task: None,
            voice_prefs: VoicePreferences::default(),
            voice_probe: None,
            voice_devices: Vec::new(),
            voice_loading: false,
            password_search_input,
            vault_provider: snap.vault_provider,
            cli_statuses: Vec::new(),
            passwords_overview: None,
            passwords_loading: false,
            passwords_importing: false,
            passwords_op_busy: false,
            passwords_error: None,
            passwords_can_delete_csv: false,
            confirm_delete_credential: None,
            confirm_delete_all_passwords: false,
            passwords_seq: 0,
            models_task: None,
            resource_task: None,
            resource_poll_task: None,
            pinned_apps_task: None,
            voice_task: None,
            passwords_load_task: None,
            passwords_import_task: None,
            passwords_op_task: None,
            _subscriptions: subscriptions,
        };
        if snap.visible && snap.section != SettingsSection::Appearance {
            view.select_section(snap.section, cx);
        } else {
            view.sync_resources_auto_poll(cx);
        }
        view
    }

    pub fn active_section(&self) -> SettingsSection {
        self.active_section
    }

    pub fn is_resources_auto_poll_active(&self) -> bool {
        self.resource_poll_task.is_some()
    }

    pub fn select_section_for_test(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.select_section(section, cx);
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, in_modal) = {
            let s = self.state.read(cx);
            (s.palette(), s.overlay == Some(ActiveOverlay::SettingsModal))
        };
        let query = self.search_input.read(cx).value().to_string();
        let visible: Vec<SettingsSection> = ALL_SECTIONS
            .into_iter()
            .filter(|s| section_matches_query(*s, &query))
            .collect();
        let section = visible
            .contains(&self.active_section)
            .then_some(self.active_section)
            .or_else(|| visible.first().copied());
        if section == Some(SettingsSection::Browser)
            && std::mem::take(&mut self.browser_data.pending_focus_history_search)
        {
            self.browser_data
                .history_search_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        let nav =
            render_settings_nav_rail(&self.search_input, &visible, section, in_modal, palette, cx)
                .into_any_element();
        let body = render_section_body(self, section, palette, cx);
        let content = v_flex()
            .w_full()
            .max_w(px(740.0))
            .mx_auto()
            .min_w_0()
            .px(px(32.0))
            .py(px(22.0))
            .child(body);
        let scroll = v_flex()
            .id("settings-section-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.section_scroll)
            .child(content);
        let pane = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(scroll)
            .child(Scrollbar::vertical(&self.section_scroll));
        h_flex()
            .items_start()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .text_color(palette.text_primary)
            .child(nav)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(palette.card)
                    .when(in_modal, |el| el.rounded_br(px(11.0)))
                    .py(px(6.0))
                    .pr(px(4.0))
                    .child(pane),
            )
    }
}
