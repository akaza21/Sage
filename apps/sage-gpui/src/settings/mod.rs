//! Sage's Settings page in Surface, and the editing options Editor shows in its Settings tab.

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
mod editor_choices;
mod editor_languages;
mod editor_option_row;
mod editor_options;
mod editor_options_tab;
mod harness_access;
mod harness_actions;
mod harness_card;
mod harness_drawer;
mod harness_mcp;
mod harness_readiness;
mod harness_strip;
mod harnesses;
mod init;
mod nav;
mod onboarding;
mod passwords;
mod passwords_rows;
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
pub(crate) use self::editor_choices::CODE_SIZES;
pub(crate) use self::editor_choices::TERMINAL_SHELLS;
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
    AnyElement, App, AppContext as _, Context, Entity, Global, InteractiveElement as _,
    IntoElement, ParentElement, Render, Styled, Subscription, Task, Window, div, px,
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
use self::shortcuts::ShortcutsPage;
use self::voice::VoiceRuntimeStatus;
use crate::runtime::{ExternalCliStatus, ExternalVaultProvider, VerifiedHarnessBinary};
use crate::state::WorkbenchState;
use crate::ui::follow_keyboard;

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
    shortcuts: Entity<ShortcutsPage>,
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

    pub fn is_resources_auto_poll_active(&self) -> bool {
        self.resource_poll_task.is_some()
    }

    pub fn select_section_for_test(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.select_section(section, cx);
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
    }
}

#[derive(Default)]
struct EditorLanguagesHost {
    view: Option<Entity<editor_languages::EditorLanguagesView>>,
    show_languages: bool,
    open_requested: bool,
    workspace_layer: bool,
}
impl Global for EditorLanguagesHost {}

pub(crate) fn request_editor_languages_tab(cx: &mut App) {
    if !cx.has_global::<EditorLanguagesHost>() {
        cx.set_global(EditorLanguagesHost::default());
    }
    let h = cx.global_mut::<EditorLanguagesHost>();
    (h.show_languages, h.open_requested) = (true, true);
}

fn render_editor_section(
    settings: &SettingsView,
    options_body: AnyElement,
    pal: crate::theme::SagePalette,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    if !cx.has_global::<EditorLanguagesHost>() {
        cx.set_global(EditorLanguagesHost::default());
    }
    let state = settings.state.clone();
    let (show_langs, ws_layer, view) = {
        let h = cx.global_mut::<EditorLanguagesHost>();
        if std::mem::take(&mut h.open_requested) {
            h.show_languages = true;
        }
        (h.show_languages, h.workspace_layer, h.view.clone())
    };
    let lang_view = view.unwrap_or_else(|| {
        let e = cx.new(|cx| editor_languages::EditorLanguagesView::new(state.clone(), window, cx));
        cx.global_mut::<EditorLanguagesHost>().view = Some(e.clone());
        e
    });
    let pill = |id, l, on, show| {
        let click = cx.listener(move |_, _, _, cx| {
            cx.global_mut::<EditorLanguagesHost>().show_languages = show;
            cx.notify();
        });
        ui::segment_pill(id, l, None, on, ui::SegmentSize::Regular, pal, click)
    };
    let tabs = ui::segmented_bar(pal)
        .child(pill(
            "settings-editor-subtab-options",
            "Options",
            !show_langs,
            false,
        ))
        .child(pill(
            "settings-editor-subtab-languages",
            "Languages",
            show_langs,
            true,
        ));
    let body = if show_langs {
        let card = sections::render_lsp_mode_card(
            &state,
            ws_layer,
            pal,
            |ws, cx| {
                cx.global_mut::<EditorLanguagesHost>().workspace_layer = ws;
                cx.notify();
            },
            cx,
        );
        rows::page(
            "Languages",
            "Native LSP servers, on-save linters, integrity-checked downloads, and path overrides.",
            pal,
        )
        .debug_selector(|| "settings-editor-languages-page".to_owned())
        .child(card)
        .child(lang_view)
        .into_any_element()
    } else {
        options_body
    };
    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(h_flex().justify_start().child(tabs))
        .child(body)
        .into_any_element()
}

fn render_lsp_dl_progress(
    id: sage_lsp::ServerId,
    dl: &crate::runtime::LspDownloadState,
    pal: crate::theme::SagePalette,
    view: gpui::WeakEntity<editor_languages::EditorLanguagesView>,
) -> gpui::AnyElement {
    let p = dl.progress.as_ref();
    let ratio = p
        .and_then(|p| {
            p.total_bytes
                .filter(|t| *t > 0)
                .map(|t| (p.bytes_downloaded as f32 / t as f32).clamp(0.0, 1.0))
        })
        .unwrap_or(0.1);
    let msg = p
        .and_then(|p| p.message.clone())
        .unwrap_or_else(|| "Downloading archive…".into());
    let mut col = v_flex().gap(px(4.0));
    if dl.downloading {
        let btn = ui::subtle_action_button(
            format!("lsp-cancel-dl-{}", id.id()),
            "Cancel",
            pal,
            move |_, _, cx| {
                let _ = view.update(cx, |t, cx| {
                    t.state.read(cx).runtime.lsp().cancel_download(id);
                    cx.notify();
                });
            },
        );
        col = col
            .child(
                h_flex()
                    .justify_between()
                    .child(ui::muted_text(px(11.5), msg, pal))
                    .child(btn),
            )
            .child(ui::utilization_bar(ratio, pal.accent, pal));
    }
    col.children(dl.error.clone().map(|e| rows::error_text(e, pal)))
        .into_any_element()
}
