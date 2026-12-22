//! Initial settings snapshot loader for `SettingsView::new`.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement, Styled, Subscription,
    Window, div,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_acp_core::{CustomAcpAgent, TitlePreferences};
use sage_workbench_store::{
    ArtifactPreferences, BrowserPreferences, EditorSettings, HarnessOverride,
    NotificationPreference, TranscriptDisplayPrefs, UiAppearance,
};

use super::actions::is_settings_visible;
use super::nav::{ALL_SECTIONS, SettingsSection, section_matches_query};
use super::{
    SettingsView, browser, chats_page, data_page, general_pages, harnesses, passwords, resources,
    sections, shortcuts, voice,
};
use crate::runtime::ExternalVaultProvider;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) fn render_section_body(
    view: &SettingsView,
    display_section: Option<SettingsSection>,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    match display_section {
        Some(SettingsSection::Appearance) => sections::render_appearance(view, palette, cx),
        Some(SettingsSection::Editor) => general_pages::render_editor(view, palette, cx),
        Some(SettingsSection::Shortcuts) => shortcuts::render_shortcuts(view, palette, cx),
        Some(SettingsSection::Harnesses) => harnesses::render_harnesses(view, palette, cx),
        Some(SettingsSection::Chats) => chats_page::render_chats(view, palette, cx),
        Some(SettingsSection::Voice) => voice::render_voice(view, palette, cx),
        Some(SettingsSection::Browser) => browser::render_browser(view, palette, cx),
        Some(SettingsSection::Passwords) => passwords::render_passwords(view, palette, cx),
        Some(SettingsSection::Resources) => resources::render_resources(view, palette, cx),
        Some(SettingsSection::Data) => data_page::render_data(view, palette, cx),
        None => div()
            .p_4()
            .text_sm()
            .text_color(palette.text_muted)
            .child("No settings match your filter.")
            .into_any_element(),
    }
}

pub(super) struct SettingsInputs {
    pub search_input: Entity<InputState>,
    pub device_name_input: Entity<InputState>,
    pub password_search_input: Entity<InputState>,
    pub harness_bin_input: Entity<InputState>,
    pub harness_cfg_input: Entity<InputState>,
    pub custom_acp_name_input: Entity<InputState>,
    pub custom_acp_exe_input: Entity<InputState>,
    pub custom_acp_args_input: Entity<TextareaState>,
    pub custom_acp_env_input: Entity<InputState>,
}

impl SettingsInputs {
    pub(super) fn new(
        device_name: &str,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> Self {
        let dev_val = device_name.to_owned();
        Self {
            search_input: cx.new(|cx| InputState::new(window, cx).placeholder("Search…")),
            device_name_input: cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder("Local device name");
                st.set_value(dev_val, window, cx);
                st
            }),
            password_search_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("Filter by site or username…")),
            harness_bin_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Auto-detected (paste absolute path to .exe, .cmd, or .bat)")
            }),
            harness_cfg_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("Default config directory")),
            custom_acp_name_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("e.g. My Local Agent")),
            custom_acp_exe_input: cx
                .new(|cx| InputState::new(window, cx).placeholder(r"C:\path\to\agent.exe")),
            custom_acp_args_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 5)
                    .placeholder("--acp\n--stdio")
            }),
            custom_acp_env_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("e.g. OPENAI_API_KEY, MY_TOKEN")),
        }
    }
}

pub(super) fn build_settings_subscriptions(
    state: &Entity<WorkbenchState>,
    inputs: &SettingsInputs,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<Subscription> {
    vec![
        cx.subscribe_in(
            &inputs.device_name_input,
            window,
            |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        ),
        cx.subscribe_in(
            &inputs.search_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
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
            },
        ),
        cx.subscribe_in(
            &inputs.password_search_input,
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
            &inputs.harness_bin_input,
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
            &inputs.harness_cfg_input,
            window,
            |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        ),
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                gpui_base::apply_system_reduce_motion(cx);
            }
        }),
        cx.observe(state, |this, _, cx| this.sync_for_state_change(cx)),
        cx.on_app_quit(|this, cx| {
            this.state
                .read(cx)
                .runtime
                .passwords()
                .clear_clipboard_on_exit();
            async {}
        }),
    ]
}

pub(super) struct InitialSettingsSnapshot {
    pub profile_dir: String,
    pub vault_provider: ExternalVaultProvider,
    pub harness_overrides: Vec<HarnessOverride>,
    pub custom_acp_agents: Vec<CustomAcpAgent>,
    pub configured_default_harness_id: Option<String>,
    pub configured_default_model_id: Option<String>,
    pub configured_default_effort: Option<String>,
    pub harness_update_check: bool,
    pub ui_appearance: UiAppearance,
    pub editor_settings: EditorSettings,
    pub title_prefs: TitlePreferences,
    pub notification_pref: NotificationPreference,
    pub artifact_prefs: ArtifactPreferences,
    pub transcript_display: TranscriptDisplayPrefs,
    pub browser_prefs: BrowserPreferences,
    pub device_name: String,
    pub section: SettingsSection,
    pub section_rev: u64,
    pub pinned_rev: u64,
    pub voice_rev: u64,
    pub visible: bool,
}

impl InitialSettingsSnapshot {
    pub(super) fn load(state: &WorkbenchState) -> Self {
        let rt = &state.runtime;
        let st = rt.settings();
        let defaults = st.new_chat_defaults().ok();
        Self {
            profile_dir: rt.profile_dir().display().to_string(),
            vault_provider: rt.vault_provider(),
            harness_overrides: rt.harness_overrides(),
            custom_acp_agents: rt.custom_acp_agents(),
            configured_default_harness_id: defaults.as_ref().and_then(|d| d.harness_id.clone()),
            configured_default_model_id: defaults.as_ref().and_then(|d| d.model_id.clone()),
            configured_default_effort: defaults.and_then(|d| d.effort),
            harness_update_check: st.harness_update_check().unwrap_or(true),
            ui_appearance: st.ui_appearance().unwrap_or_default(),
            editor_settings: st.editor_settings().unwrap_or_default(),
            title_prefs: st.title_preferences().unwrap_or_default(),
            notification_pref: st.notification_preference().unwrap_or_default(),
            artifact_prefs: st.artifact_preferences().unwrap_or_default(),
            transcript_display: state.transcript_display,
            browser_prefs: st.browser_preferences().unwrap_or_default(),
            device_name: state.local_device_name().to_owned(),
            section: state
                .requested_settings_section
                .unwrap_or(SettingsSection::Appearance),
            section_rev: state.settings_section_rev,
            pinned_rev: state.pinned_apps_rev,
            voice_rev: state.voice_state.status_rev,
            visible: is_settings_visible(state),
        }
    }
}
