//! Unified Sage Settings view shared by Editor's `Settings` tab and Agent's `SettingsModal`.

mod actions;
mod browser;
mod browser_ops;
mod chats_page;
mod chats_titles;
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
mod passwords;
mod passwords_rows;
mod probes;
mod resources;
mod sections;
mod shortcuts;
mod ui;
mod voice;

pub use self::actions::is_settings_visible;
pub use self::harness_actions::{join_multiline_args, parse_multiline_args};
pub use self::harness_readiness::{
    HarnessCardState, HarnessReadinessGroup, card_status_summary, classify_harness_readiness,
    format_unavailable_reason, is_harness_visible_in_settings, readiness_group,
    visible_harnesses_grouped,
};
pub use self::shortcuts::{EDITOR_SHORTCUTS, TERMINAL_SHORTCUTS, WORKBENCH_SHORTCUTS};

use gpui::{
    Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window, div,
    px,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    scroll::ScrollableElement as _,
    v_flex,
};
use sage_acp_core::{CustomAcpAgent, TitlePreferences};
use sage_browser::PasswordsOverview;
use sage_domain::harness::ModelOption;
use sage_resource_monitor::ResourceSnapshot;
use sage_voice::VoiceInputDevice;
use sage_workbench_store::{
    ArtifactPreferences, BrowserPreferences, EditorSettings, HarnessOverride,
    NotificationPreference, PinnedAppRecord, VoicePreferences,
};

use self::actions::HarnessSignatureKey;
use self::init::{InitialSettingsSnapshot, SettingsInputs};
use self::nav::{ALL_SECTIONS, SettingsSection, render_settings_nav_rail, section_matches_query};
use self::voice::VoiceRuntimeStatus;
use crate::runtime::{ExternalCliStatus, ExternalVaultProvider, VerifiedHarnessBinary};
use crate::state::WorkbenchState;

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
    pub(super) editor_settings: EditorSettings,
    pub(super) title_prefs: TitlePreferences,
    pub(super) title_model_harness_id: Option<String>,
    pub(super) notification_pref: NotificationPreference,
    pub(super) artifact_prefs: ArtifactPreferences,
    pub(super) resource_snapshot: Option<ResourceSnapshot>,
    pub(super) active_terminals: usize,
    pub(super) resources_loading: bool,
    pub(super) browser_prefs: BrowserPreferences,
    pub(super) browser_dev_mode: bool,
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
    pub(super) pinned_apps_task: Option<Task<()>>,
    pub(super) voice_task: Option<Task<()>>,
    pub(super) passwords_load_task: Option<Task<()>>,
    pub(super) passwords_import_task: Option<Task<()>>,
    pub(super) passwords_op_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let snap = InitialSettingsSnapshot::load(state.read(cx));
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
        } = SettingsInputs::new(&snap.device_name, window, cx);

        let subscriptions = vec![
            cx.subscribe_in(
                &device_name_input,
                window,
                |_, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(&search_input, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    let query = this.search_input.read(cx).value().to_string();
                    if !section_matches_query(this.active_section, &query)
                        && let Some(first) = ALL_SECTIONS
                            .into_iter()
                            .find(|sec| section_matches_query(*sec, &query))
                    {
                        this.select_section(first, cx);
                        return;
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &password_search_input,
                window,
                |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change)
                        && this.active_section == SettingsSection::Passwords
                    {
                        this.refresh_passwords_overview(cx);
                    }
                },
            ),
            cx.subscribe_in(
                &harness_bin_input,
                window,
                |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        if this.harness_verify_result.is_some() || this.harness_verifying {
                            this.verify_seq = this.verify_seq.wrapping_add(1);
                            this.harness_verifying = false;
                            this.harness_verify_result = None;
                            this.verify_task = None;
                        }
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &harness_cfg_input,
                window,
                |_, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.observe(&state, |this, _, cx| this.sync_for_state_change(cx)),
            cx.on_app_quit(|this, cx| {
                this.state
                    .read(cx)
                    .runtime
                    .passwords()
                    .clear_clipboard_on_exit();
                async {}
            }),
        ];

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
            editor_settings: snap.editor_settings,
            title_prefs: snap.title_prefs,
            title_model_harness_id: None,
            notification_pref: snap.notification_pref,
            artifact_prefs: snap.artifact_prefs,
            resource_snapshot: None,
            active_terminals: 0,
            resources_loading: false,
            browser_prefs: snap.browser_prefs,
            browser_dev_mode: snap.browser_dev_mode,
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
            pinned_apps_task: None,
            voice_task: None,
            passwords_load_task: None,
            passwords_import_task: None,
            passwords_op_task: None,
            _subscriptions: subscriptions,
        };
        if snap.visible && snap.section != SettingsSection::Appearance {
            view.select_section(snap.section, cx);
        }
        view
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let query = self.search_input.read(cx).value().to_string();
        let visible_sections: Vec<SettingsSection> = ALL_SECTIONS
            .into_iter()
            .filter(|section| section_matches_query(*section, &query))
            .collect();
        let display_section = if visible_sections.contains(&self.active_section) {
            Some(self.active_section)
        } else {
            visible_sections.first().copied()
        };

        h_flex()
            .items_start()
            .size_full()
            .min_h_0()
            .rounded(px(10.0))
            .bg(palette.card)
            .border_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .text_color(palette.text_primary)
            .child(render_settings_nav_rail(
                &self.search_input,
                &visible_sections,
                display_section,
                palette,
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_4()
                    .overflow_y_scrollbar()
                    .child(match display_section {
                        Some(SettingsSection::Appearance) => {
                            sections::render_appearance(self, palette, cx)
                        }
                        Some(SettingsSection::Editor) => {
                            general_pages::render_editor(self, palette, cx)
                        }
                        Some(SettingsSection::Shortcuts) => {
                            shortcuts::render_shortcuts(self, palette, cx)
                        }
                        Some(SettingsSection::Harnesses) => {
                            harnesses::render_harnesses(self, palette, cx)
                        }
                        Some(SettingsSection::Chats) => chats_page::render_chats(self, palette, cx),
                        Some(SettingsSection::Voice) => voice::render_voice(self, palette, cx),
                        Some(SettingsSection::Browser) => {
                            browser::render_browser(self, palette, cx)
                        }
                        Some(SettingsSection::Passwords) => {
                            passwords::render_passwords(self, palette, cx)
                        }
                        Some(SettingsSection::Resources) => {
                            resources::render_resources(self, palette, cx)
                        }
                        Some(SettingsSection::Data) => data_page::render_data(self, palette, cx),
                        None => div()
                            .p_4()
                            .text_sm()
                            .text_color(palette.text_muted)
                            .child("No settings match your filter.")
                            .into_any_element(),
                    }),
            )
    }
}
