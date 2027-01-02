//! How Settings starts, and which page it shows.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement, Styled, Subscription,
    Window, div,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_workbench_store::VoicePreferences;

use super::browser_data::BrowserDataState;
use super::nav::SettingsSection;
use super::shortcuts::ShortcutsPage;
use super::{
    EditorOptions, SettingsView, browser, chats_page, data_page, harnesses, passwords,
    remote_hosts, resources, sections, surface_page, updates, voice,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};

pub(super) fn render_section_body(
    view: &SettingsView,
    display_section: Option<SettingsSection>,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let page = match display_section {
        Some(SettingsSection::Appearance) => sections::render_appearance(view, palette, cx),
        Some(SettingsSection::Surface) => surface_page::render_surface(view, palette, cx),
        Some(SettingsSection::RemoteHosts) => {
            return remote_hosts::render_remote_hosts(view, palette, cx);
        }
        Some(SettingsSection::Editor) => return view.editor_options.clone().into_any_element(),
        Some(SettingsSection::Shortcuts) => return view.shortcuts.clone().into_any_element(),
        Some(SettingsSection::Harnesses) => return harnesses::render_harnesses(view, palette, cx),
        Some(SettingsSection::Chats) => chats_page::render_chats(view, palette, cx),
        Some(SettingsSection::Voice) => voice::render_voice(view, palette, cx),
        Some(SettingsSection::Browser) => browser::render_browser(view, palette, cx),
        Some(SettingsSection::Passwords) => passwords::render_passwords(view, palette, cx),
        Some(SettingsSection::Resources) => resources::render_resources(view, palette, cx),
        Some(SettingsSection::Data) => data_page::render_data(view, palette, cx),
        None => div()
            .p_4()
            .text_size(ui_px(12.0))
            .text_color(palette.text_muted)
            .child("No settings match your filter."),
    };
    page.into_any_element()
}

impl SettingsView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = state.read(cx);
        let (theme, preset) = (now.theme, now.dark_preset);
        let device_name = now.local_device_name().to_owned();
        let profile_dir = now.runtime.profile_dir().to_path_buf();
        let ui_appearance = now.runtime.settings().ui_appearance().unwrap_or_default();
        sage_gpui_core::theme::sync_appearance_tokens(&ui_appearance);
        sage_gpui_core::ui::apply_reduced_motion(ui_appearance.reduced_motion, cx);
        sage_gpui_core::theme::apply_sage_theme_preset(theme, preset, Some(window), cx);

        let mut input = |placeholder: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let search_input = input("Search settings…");
        let device_name_input = input("Name of this device");
        let password_search_input = input("Filter by site or username…");
        let harness_bin_input = input("Auto-detected (paste absolute path to .exe, .cmd, or .bat)");
        let harness_cfg_input = input("Default config directory");
        let custom_acp_name_input = input("e.g. My Local Agent");
        let custom_acp_exe_input = input(r"C:\path\to\agent.exe");
        device_name_input.update(cx, |input, cx| input.set_value(device_name, window, cx));
        let custom_acp_args_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 5)
                .placeholder("--acp\n--stdio")
        });
        let browser_data = BrowserDataState::new(window, cx);
        let remote_hosts = remote_hosts::RemoteHostsSettingsState::new(window, cx);
        let updates = updates::AppUpdatesState::new(&profile_dir, window, cx);
        let editor_options = cx.new(|cx| EditorOptions::new(state.clone(), window, cx));
        let shortcuts = cx.new(|cx| ShortcutsPage::new(state.clone(), window, cx));

        let _subscriptions = vec![
            cx.subscribe(&device_name_input, |this, _, event, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.save_local_device_name(cx),
                _ => {}
            }),
            on_change(&updates.source_dir_input, cx, |_, cx| cx.notify()),
            on_change(&harness_cfg_input, cx, |_, cx| cx.notify()),
            on_change(&search_input, cx, |this, cx| {
                this.confirming = None;
                match this.shown_section(&this.listed_sections(cx)) {
                    Some(first) if first != this.active_section => this.select_section(first, cx),
                    _ => cx.notify(),
                }
            }),
            on_change(&password_search_input, cx, |this, cx| {
                this.confirming = None;
                if this.active_section == SettingsSection::Passwords {
                    this.refresh_passwords_overview(cx);
                }
            }),
            on_change(&browser_data.history_search_input, cx, |this, cx| {
                if this.active_section == SettingsSection::Browser {
                    this.refresh_browser_history(cx);
                }
            }),
            on_change(&harness_bin_input, cx, |this, cx| {
                if this.harness_verify_result.is_some() || this.harness_verifying {
                    this.verify_seq = this.verify_seq.wrapping_add(1);
                    this.harness_verifying = false;
                    this.harness_verify_result = None;
                    this.verify_task = None;
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    gpui_base::apply_system_reduce_motion(cx);
                }
            }),
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.sync_for_state_change(window, cx)
            }),
            cx.on_app_quit(|this, cx| {
                let runtime = &this.state.read(cx).runtime;
                runtime.passwords().clear_clipboard_on_exit();
                async {}
            }),
        ];

        let now = state.read(cx);
        let runtime = &now.runtime;
        let settings = runtime.settings();
        let defaults = settings.new_chat_defaults().unwrap_or_default();
        let mut view = Self {
            state: state.clone(),
            active_section: now
                .requested_settings_section
                .unwrap_or(SettingsSection::Appearance),
            was_visible: now.settings_page_open(),
            last_settings_section_rev: now.settings_section_rev,
            last_pinned_apps_rev: now.pinned_apps_rev,
            last_voice_status_rev: now.voice_state.status_rev,
            search_input,
            device_name_input,
            profile_dir: runtime.profile_dir().display().to_string(),
            harness_models: Vec::new(),
            harness_models_for: None,
            harness_signature: Vec::new(),
            harness_models_loaded: false,
            harness_models_loading: false,
            configured_default_harness_id: defaults.harness_id,
            configured_default_model_id: defaults.model_id,
            configured_default_effort: defaults.effort,
            section_scroll: gpui::ScrollHandle::new(),
            harness_update_check: settings.harness_update_check().unwrap_or(true),
            models_seq: 0,
            harness_overrides: runtime.harness_overrides(),
            unusable_harness_paths: Vec::new(),
            expanded_harness_id: None,
            harness_access: None,
            harness_mcp: None,
            harness_draft_for: None,
            harness_bin_input,
            harness_cfg_input,
            harness_verifying: false,
            harness_verify_result: None,
            harness_cfg_error: None,
            verify_seq: 0,
            verify_task: None,
            custom_acp_agents: runtime.custom_acp_agents(),
            custom_acp_form_open: false,
            custom_acp_draft_kept: false,
            editing_custom_acp_id: None,
            custom_acp_busy: false,
            custom_acp_task: None,
            custom_acp_name_input,
            custom_acp_exe_input,
            custom_acp_args_input,
            ui_appearance,
            theme_grid_cols: 3,
            editor_options,
            shortcuts,
            title_prefs: settings.title_preferences().unwrap_or_default(),
            title_model_harness_id: None,
            notification_pref: settings.notification_preference().unwrap_or_default(),
            artifact_prefs: settings.artifact_preferences().unwrap_or_default(),
            transcript_display: now.transcript_display,
            resource_snapshot: None,
            active_terminals: 0,
            resources_loading: false,
            resource_poll_gen: 0,
            browser_prefs: settings.browser_preferences().unwrap_or_default(),
            browser_data,
            pinned_apps: Vec::new(),
            pinned_project_id: None,
            pinned_apps_loaded: false,
            pinned_apps_loading: false,
            confirming: None,
            editing_pinned_app_id: None,
            stale_cutoff_days: 90,
            stale_preview_count: None,
            stale_busy: false,
            stale_task: None,
            archived_scope: None,
            archived_page: 0,
            archived_busy: false,
            archived_task: None,
            data_storage: Default::default(),
            voice_prefs: VoicePreferences::default(),
            voice_probe: None,
            voice_devices: Vec::new(),
            voice_loading: false,
            voice_folder_checking: false,
            voice_folder_error: None,
            voice_folder_task: None,
            password_search_input,
            vault_provider: runtime.vault_provider(),
            cli_statuses: Vec::new(),
            passwords_overview: None,
            passwords_loading: false,
            passwords_importing: false,
            passwords_op_busy: false,
            passwords_error: None,
            passwords_can_delete_csv: false,
            passwords_seq: 0,
            models_task: None,
            resource_task: None,
            resource_poll_task: None,
            pinned_apps_task: None,
            voice_task: None,
            passwords_load_task: None,
            passwords_import_task: None,
            passwords_op_task: None,
            remote_hosts,
            add_harness_modal: None,
            updates,
            _subscriptions,
        };
        if view.was_visible && view.active_section != SettingsSection::Appearance {
            view.select_section(view.active_section, cx);
        } else {
            view.sync_resources_auto_poll(cx);
        }
        view
    }

    pub fn device_name_input_for_test(&self) -> Entity<InputState> {
        self.device_name_input.clone()
    }
}

fn on_change(
    input: &Entity<InputState>,
    cx: &mut Context<SettingsView>,
    changed: impl Fn(&mut SettingsView, &mut Context<SettingsView>) + 'static,
) -> Subscription {
    cx.subscribe(input, move |this, _, event, cx| {
        if matches!(event, InputEvent::Change) {
            changed(this, cx);
        }
    })
}
