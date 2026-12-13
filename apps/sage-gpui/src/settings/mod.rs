//! Unified Sage Settings view shared by Editor's `Settings` tab and Agent's `SettingsModal`.

mod actions;
mod browser;
mod custom_acp;
mod general_pages;
mod harness_actions;
mod harness_card;
mod harness_drawer;
mod harnesses;
mod nav;
mod passwords;
mod passwords_rows;
mod probes;
mod resources;
mod sections;
mod shortcuts;
mod ui;
mod voice;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Window, div, px,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use sage_acp_core::{CustomAcpAgent, TitlePreferences};
use sage_browser::PasswordsOverview;
use sage_domain::harness::ModelOption;
use sage_resource_monitor::ResourceSnapshot;
use sage_voice::VoiceInputDevice;
use sage_workbench_store::{EditorSettings, HarnessOverride, PinnedAppRecord, VoicePreferences};

use self::actions::HarnessSignatureKey;
use self::nav::{ALL_SECTIONS, SettingsSection, render_settings_nav_rail, section_matches_query};
use self::voice::VoiceRuntimeStatus;
use crate::runtime::{ExternalCliStatus, ExternalVaultProvider, VerifiedHarnessBinary};
use crate::state::WorkbenchState;

/// Interactive Settings view rendered inside Editor's `Settings` tab or Agent's `SettingsModal`.
pub struct SettingsView {
    pub state: Entity<WorkbenchState>,
    active_section: SettingsSection,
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
    pub(super) custom_acp_args_input: Entity<InputState>,
    pub(super) custom_acp_env_input: Entity<InputState>,
    pub(super) editor_settings: EditorSettings,
    pub(super) title_prefs: TitlePreferences,
    pub(super) resource_snapshot: Option<ResourceSnapshot>,
    pub(super) active_terminals: usize,
    pub(super) resources_loading: bool,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) pinned_project_id: Option<String>,
    pub(super) pinned_apps_loaded: bool,
    pub(super) pinned_apps_loading: bool,
    pub(super) confirm_delete_pinned: Option<String>,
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
        let (
            profile_dir,
            vault_provider,
            harness_overrides,
            custom_acp_agents,
            editor_settings,
            title_prefs,
        ) = {
            let rt = &state.read(cx).runtime;
            let st = rt.settings();
            (
                rt.profile_dir().display().to_string(),
                rt.vault_provider(),
                rt.harness_overrides(),
                rt.custom_acp_agents(),
                st.editor_settings().unwrap_or_default(),
                st.title_preferences().unwrap_or_default(),
            )
        };

        let (
            initial_device_name,
            initial_section,
            initial_section_rev,
            initial_pinned_rev,
            initial_voice_rev,
        ) = {
            let s = state.read(cx);
            (
                s.local_device_name().to_owned(),
                s.requested_settings_section
                    .unwrap_or(SettingsSection::Appearance),
                s.settings_section_rev,
                s.pinned_apps_rev,
                s.voice_state.status_rev,
            )
        };
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let device_name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Local device name");
            st.set_value(initial_device_name, window, cx);
            st
        });
        let device_name_sub = cx.subscribe_in(
            &device_name_input,
            window,
            |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let password_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by site or username..."));
        let harness_bin_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Auto-detected (paste absolute path to .exe or .cmd)")
        });
        let harness_cfg_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Default config directory"));
        let custom_acp_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. My Local Agent"));
        let custom_acp_exe_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\path\to\agent.exe"));
        let custom_acp_args_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. --acp --stdio"));
        let custom_acp_env_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. OPENAI_API_KEY, MY_TOKEN"));
        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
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
            },
        );
        let password_search_sub = cx.subscribe_in(
            &password_search_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change)
                    && this.active_section == SettingsSection::Passwords
                {
                    this.refresh_passwords_overview(cx);
                }
            },
        );
        let harness_bin_sub = cx.subscribe_in(
            &harness_bin_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change)
                    && (this.harness_verify_result.is_some() || this.harness_verifying)
                {
                    this.verify_seq = this.verify_seq.wrapping_add(1);
                    this.harness_verifying = false;
                    this.harness_verify_result = None;
                    this.verify_task = None;
                    cx.notify();
                }
            },
        );
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.sync_for_state_change(cx);
        });
        let quit_sub = cx.on_app_quit(|this, cx| {
            this.state
                .read(cx)
                .runtime
                .passwords()
                .clear_clipboard_on_exit();
            async {}
        });

        let mut view = Self {
            state,
            active_section: initial_section,
            last_settings_section_rev: initial_section_rev,
            last_pinned_apps_rev: initial_pinned_rev,
            last_voice_status_rev: initial_voice_rev,
            search_input,
            device_name_input,
            profile_dir,
            harness_models: Vec::new(),
            harness_models_for: None,
            harness_signature: Vec::new(),
            harness_models_loaded: false,
            harness_models_loading: false,
            rediscovering_harnesses: false,
            models_seq: 0,
            harness_overrides,
            expanded_harness_id: None,
            harness_bin_input,
            harness_cfg_input,
            harness_verifying: false,
            harness_verify_result: None,
            harness_cfg_error: None,
            verify_seq: 0,
            verify_task: None,
            custom_acp_agents,
            custom_acp_form_open: false,
            editing_custom_acp_id: None,
            custom_acp_busy: false,
            custom_acp_task: None,
            custom_acp_name_input,
            custom_acp_exe_input,
            custom_acp_args_input,
            custom_acp_env_input,
            editor_settings,
            title_prefs,
            resource_snapshot: None,
            active_terminals: 0,
            resources_loading: false,
            pinned_apps: Vec::new(),
            pinned_project_id: None,
            pinned_apps_loaded: false,
            pinned_apps_loading: false,
            confirm_delete_pinned: None,
            voice_prefs: VoicePreferences::default(),
            voice_probe: None,
            voice_devices: Vec::new(),
            voice_loading: false,
            password_search_input,
            vault_provider,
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
            _subscriptions: vec![
                search_sub,
                device_name_sub,
                password_search_sub,
                harness_bin_sub,
                state_sub,
                quit_sub,
            ],
        };
        if initial_section != SettingsSection::Appearance {
            view.select_section(initial_section, cx);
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
                        Some(SettingsSection::Chats) => {
                            general_pages::render_chats(self, palette, cx)
                        }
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
                        Some(SettingsSection::Data) => {
                            general_pages::render_data(self, palette, cx)
                        }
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
