//! Sage's unified Settings page in Surface (all 12 calm grouped sections, including Editor).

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
mod dismiss;
mod editor_languages;
mod editor_option_row;
mod editor_options;
mod editor_options_tab;
mod editor_preview;
mod harness_access;
mod harness_actions;
mod harness_card;
mod harness_drawer;
mod harness_inline;
mod harness_mcp;
pub(crate) use sage_gpui_core::settings_shared::{editor_choices, harness_readiness};
mod harnesses;
mod init;
mod nav;
mod onboarding;
mod passwords;
mod passwords_rows;
mod popovers;
mod probes;
mod remote_hosts;
mod resources;
mod rows;
mod sections;
mod shortcuts;
mod surface_page;
mod ui;
mod ui_metrics;
mod updates;
mod updates_view;
mod voice;

pub use self::actions::should_poll_resources;
pub use self::curated_themes::{CURATED_THEMES, CuratedTheme, active_curated_theme_id};
pub use self::editor_options::EditorOptions;
pub use self::harness_actions::{join_multiline_args, parse_multiline_args};
pub use self::harness_readiness::{
    HarnessAuthDisplay, HarnessCardState, HarnessSummaryCounts, ModelMenuEmptyState,
    card_status_summary, classify_harness_auth, classify_harness_readiness,
    default_selector_harnesses, format_unavailable_reason, is_harness_visible_in_settings,
    resolve_displayed_default_harness_id, summarize_harnesses, visible_harnesses_grouped,
};
pub(crate) use self::onboarding::OnboardingView;
pub use self::probes::RESOURCES_AUTO_POLL_INTERVAL_SECS;
pub use self::resources::{format_cpu_percent, format_process_count};

use gpui::{
    Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window, div,
    px,
};
use gpui_component::{
    h_flex,
    input::{InputState, TextareaState},
    scroll::Scrollbar,
    v_flex,
};
use sage_acp_core::{CustomAcpAgent, TitlePreferences};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_browser::PasswordsOverview;
use sage_domain::harness::ModelOption;
use sage_resource_monitor::ResourceSnapshot;
use sage_voice::VoiceInputDevice;
use sage_workbench_store::{
    ArtifactPreferences, BrowserPreferences, HarnessOverride, NotificationPreference,
    PinnedAppRecord, TranscriptDisplayPrefs, UiAppearance, VoicePreferences,
};

use self::actions::HarnessSignatureKey;
use self::init::render_section_body;
use self::nav::{SettingsSection, render_settings_nav_rail};
use self::popovers::{SettingsPopover, render_editor_section, render_settings_popover};
use self::shortcuts::ShortcutsPage;
use self::voice::VoiceRuntimeStatus;
use sage_gpui_core::popover::{BoundsCell, PopoverAnchor};
use sage_gpui_core::runtime::{ExternalCliStatus, ExternalVaultProvider, VerifiedHarnessBinary};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::ui::follow_keyboard;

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
    pub(super) configured_default_harness_id: Option<String>,
    pub(super) configured_default_model_id: Option<String>,
    pub(super) configured_default_effort: Option<String>,
    pub(super) section_scroll: gpui::ScrollHandle,
    pub(super) default_harness_panel_bounds: BoundsCell,
    pub(in crate::settings) open_popover: Option<(SettingsPopover, PopoverAnchor)>,
    pub(super) review_path_harness_id: Option<String>,
    pub(super) other_agents_expanded: bool,
    pub(super) harness_update_check: bool,
    pub(super) models_seq: u64,
    pub(super) harness_overrides: Vec<HarnessOverride>,
    pub(super) unusable_harness_paths: Vec<String>,
    pub(super) expanded_harness_id: Option<String>,
    harness_access: Option<SessionAccessMode>,
    harness_mcp: Option<Entity<harness_mcp::McpServers>>,
    pub(super) harness_draft_for: Option<String>,
    pub(super) harness_bin_input: Entity<InputState>,
    pub(super) harness_cfg_input: Entity<InputState>,
    pub(super) harness_verifying: bool,
    pub(super) harness_verify_result: Option<Result<VerifiedHarnessBinary, String>>,
    pub(super) harness_cfg_error: Option<String>,
    pub(super) verify_seq: u64,
    pub(super) verify_task: Option<Task<()>>,
    pub(super) custom_acp_agents: Vec<CustomAcpAgent>,
    pub(super) custom_acp_form_open: bool,
    pub(super) custom_acp_draft_kept: bool,
    pub(super) editing_custom_acp_id: Option<String>,
    pub(super) custom_acp_busy: bool,
    pub(super) custom_acp_task: Option<Task<()>>,
    pub(super) custom_acp_name_input: Entity<InputState>,
    pub(super) custom_acp_exe_input: Entity<InputState>,
    pub(super) custom_acp_args_input: Entity<TextareaState>,
    pub(super) ui_appearance: UiAppearance,
    pub(super) theme_grid_cols: u16,
    editor_options: Entity<EditorOptions>,
    pub(in crate::settings) shortcuts: Entity<ShortcutsPage>,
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
    pub(super) confirming: Option<String>,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) pinned_project_id: Option<String>,
    pub(super) pinned_apps_loaded: bool,
    pub(super) pinned_apps_loading: bool,
    pub(super) editing_pinned_app_id: Option<String>,
    pub(super) stale_cutoff_days: i64,
    pub(super) stale_preview_count: Option<u64>,
    pub(super) stale_busy: bool,
    pub(super) stale_task: Option<Task<()>>,
    pub(super) archived_scope: Option<String>,
    pub(super) archived_page: usize,
    pub(super) archived_busy: bool,
    pub(super) archived_task: Option<Task<()>>,
    pub(super) voice_prefs: VoicePreferences,
    pub(in crate::settings) voice_probe: Option<VoiceRuntimeStatus>,
    pub(super) voice_devices: Vec<VoiceInputDevice>,
    pub(super) voice_loading: bool,
    pub(super) voice_folder_checking: bool,
    pub(super) voice_folder_error: Option<String>,
    pub(super) voice_folder_task: Option<Task<()>>,
    pub(super) expanded_voice_model_id: Option<&'static str>,
    pub(super) password_search_input: Entity<InputState>,
    pub(super) vault_provider: ExternalVaultProvider,
    pub(super) cli_statuses: Vec<ExternalCliStatus>,
    pub(super) passwords_overview: Option<PasswordsOverview>,
    pub(super) passwords_loading: bool,
    pub(super) passwords_importing: bool,
    pub(super) passwords_op_busy: bool,
    pub(super) passwords_error: Option<String>,
    pub(super) passwords_can_delete_csv: bool,
    pub(super) passwords_seq: u64,
    pub(super) passwords_vault_open: bool,
    pub(super) passwords_import_open: bool,
    pub(super) passwords_providers_open: bool,
    pub(super) models_task: Option<Task<()>>,
    pub(super) resource_task: Option<Task<()>>,
    pub(super) resource_poll_task: Option<Task<()>>,
    pub(super) pinned_apps_task: Option<Task<()>>,
    pub(super) voice_task: Option<Task<()>>,
    pub(super) passwords_load_task: Option<Task<()>>,
    pub(super) passwords_import_task: Option<Task<()>>,
    pub(super) passwords_op_task: Option<Task<()>>,
    pub(super) remote_hosts: remote_hosts::RemoteHostsSettingsState,
    pub(in crate::settings) updates: updates::AppUpdatesState,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn active_section(&self) -> SettingsSection {
        self.active_section
    }

    pub fn editor_options(&self) -> &Entity<EditorOptions> {
        &self.editor_options
    }

    pub fn is_resources_auto_poll_active(&self) -> bool {
        self.resource_poll_task.is_some()
    }

    pub fn select_section_for_test(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.select_section(section, cx);
    }

    #[doc(hidden)]
    pub fn set_passwords_error_for_test(&mut self, err: String, cx: &mut Context<Self>) {
        self.passwords_overview = None;
        self.passwords_error = Some(err);
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let visible = self.listed_sections(cx);
        let section = self.shown_section(&visible);
        if section == Some(SettingsSection::Browser)
            && std::mem::take(&mut self.browser_data.pending_focus_history_search)
        {
            self.browser_data
                .history_search_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        let nav = render_settings_nav_rail(&self.search_input, &visible, section, palette, cx)
            .into_any_element();
        let body = if section == Some(SettingsSection::Editor) {
            render_editor_section(
                self,
                self.editor_options.clone().into_any_element(),
                palette,
                window,
                cx,
            )
        } else {
            render_section_body(self, section, palette, cx)
        };
        let popover = render_settings_popover(self, palette, window, cx);
        let content = v_flex()
            .w_full()
            .max_w(px(836.0))
            .mx_auto()
            .min_w_0()
            .px(px(32.0))
            .py(px(36.0))
            .child(body);
        let scroll = v_flex().size_full().child(content);
        let pane = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(follow_keyboard(
                scroll,
                "settings-section-scroll",
                &self.section_scroll,
            ))
            .child(Scrollbar::vertical(&self.section_scroll));
        h_flex()
            .relative()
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
                    .py(px(6.0))
                    .pr(px(4.0))
                    .child(pane),
            )
            .children(popover)
    }
}
