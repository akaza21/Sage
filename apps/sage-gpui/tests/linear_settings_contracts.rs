//! Black-box contract tests for Wave 4 Lane 2 (`linear-settings`):
//!
//! Contracts locked in:
//! 1. Resources live auto-polling (`RESOURCES_AUTO_POLL_INTERVAL_SECS == 3`) starts ONLY while
//!    Settings is visible AND `SettingsSection::Resources` is active, and stops immediately when
//!    switching away to another section or closing Settings (both Agent modal and Editor tab).
//! 2. Curated Linear Themes (`CURATED_THEMES`) map deterministically from persisted appearance
//!    without disconnected accent swatches, and `default_selector_harnesses` +
//!    `visible_harnesses_grouped` exclude uninstalled and generic-robot observation-only entries.
//! 3. Persisted Settings round-trips (curated themes, density/font/width/motion, sidebar
//!    enrichment, editor settings, browser/notification/artifact prefs) survive SQLite reopen.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_service::{HarnessQuotaDto, ProviderUsageSummaryDto};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{
    HarnessBrand, HarnessDefinition, HarnessSignIn, HarnessTransport, HarnessUnavailableReason,
    OfferedAuthKind, OfferedAuthMethod,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::settings::{
    CURATED_THEMES, HarnessAuthDisplay, HarnessSummaryCounts, ModelMenuEmptyState,
    RESOURCES_AUTO_POLL_INTERVAL_SECS, SettingsView, active_curated_theme_id,
    classify_harness_auth, classify_harness_readiness, curated_theme_by_id,
    default_selector_harnesses, format_cpu_percent, format_process_count, is_settings_visible,
    resolve_displayed_default_harness_id, settings_modal_dimensions, should_poll_resources,
    summarize_harnesses, visible_harnesses_grouped,
};
use sage_gpui::state::{ActiveOverlay, EditorTab, EditorTabKind, SettingsSection, WorkbenchState};
use sage_gpui::theme::{DarkThemePreset, parse_hex_rgb};
use sage_workbench_store::{
    ArtifactPreferences, BrowserPreferences, ConversationWidth, EditorValue,
    NotificationPreference, SettingsStore, SidebarEnrichment, UiAppearance, UiDensity, UiTheme,
};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-linear-settings-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn harness_def(
    id: &str,
    name: &str,
    install_state: &str,
    source: &str,
    brand: Option<HarnessBrand>,
    unavailable_reason: Option<HarnessUnavailableReason>,
) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        install_state: install_state.into(),
        source: source.into(),
        transport: HarnessTransport::Acp,
        binding_id: (install_state == "available").then(|| format!("{id}-acp")),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: Some("1.2.3".into()),
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason,
        sign_in: None,
        brand,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: (install_state == "available").then(|| format!("/usr/local/bin/{id}")),
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

#[gpui::test]
fn resources_live_auto_poll_lifecycle_contract(cx: &mut TestAppContext) {
    assert_eq!(RESOURCES_AUTO_POLL_INTERVAL_SECS, 3);
    cx.update(gpui_component::init);

    let profile = temp_dir("poll");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (view, vcx) = cx.add_window_view(|window, cx| SettingsView::new(state.clone(), window, cx));

    // Hidden in Agent mode -> polling must NOT start even if section is switched to Resources.
    vcx.read(|cx| {
        assert!(!is_settings_visible(state.read(cx)));
        assert!(!should_poll_resources(
            state.read(cx),
            SettingsSection::Resources
        ));
        assert!(!view.read(cx).is_resources_auto_poll_active());
    });

    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Resources, cx);
    });
    vcx.run_until_parked();
    vcx.read(|cx| {
        assert!(
            !view.read(cx).is_resources_auto_poll_active(),
            "hidden Settings must never start background Resources auto-polling"
        );
    });

    // Open Settings modal on Appearance -> still must NOT poll Resources.
    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Appearance, cx);
    });
    state.update(vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::SettingsModal);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.read(|cx| {
        assert!(is_settings_visible(state.read(cx)));
        assert!(!view.read(cx).is_resources_auto_poll_active());
    });

    // Switch to Resources while visible -> 3s live auto-poll MUST start.
    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Resources, cx);
    });
    vcx.run_until_parked();
    vcx.read(|cx| {
        assert!(should_poll_resources(
            state.read(cx),
            view.read(cx).active_section()
        ));
        assert!(
            view.read(cx).is_resources_auto_poll_active(),
            "visible Resources section must start live 3s auto-poll"
        );
    });

    // Switch section away to Harnesses -> auto-poll MUST stop immediately.
    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Harnesses, cx);
    });
    vcx.run_until_parked();
    vcx.read(|cx| {
        assert!(
            !view.read(cx).is_resources_auto_poll_active(),
            "switching away from Resources must cancel auto-poll immediately"
        );
    });

    // Return to Resources, then close Settings modal -> auto-poll MUST stop immediately.
    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Resources, cx);
    });
    vcx.run_until_parked();
    vcx.read(|cx| assert!(view.read(cx).is_resources_auto_poll_active()));

    state.update(vcx, |s, cx| {
        s.overlay = None;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.read(|cx| {
        assert!(
            !view.read(cx).is_resources_auto_poll_active(),
            "closing Settings modal must cancel Resources auto-poll for 0% idle CPU"
        );
    });

    // Editor Settings tab visibility also gates the same lifecycle cleanly.
    state.update(vcx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.editor_tabs = vec![EditorTab {
            id: "settings".into(),
            title: "Settings".into(),
            kind: EditorTabKind::Settings,
        }];
        s.active_editor_tab_id = Some("settings".into());
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.read(|cx| assert!(view.read(cx).is_resources_auto_poll_active()));

    state.update(vcx, |s, cx| {
        s.active_editor_tab_id = None;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.read(|cx| assert!(!view.read(cx).is_resources_auto_poll_active()));

    let _ = fs::remove_dir_all(&profile);
}

#[test]
fn curated_themes_and_harnesses_model_without_uninstalled_robots_contract() {
    let ids: Vec<&str> = CURATED_THEMES.iter().map(|t| t.id).collect();
    assert_eq!(
        ids,
        vec![
            "linear-charcoal",
            "obsidian",
            "warm-slate",
            "light",
            "system"
        ]
    );
    for theme in CURATED_THEMES {
        assert!(parse_hex_rgb(theme.dark_accent_hex).is_some());
        assert!(parse_hex_rgb(theme.light_accent_hex).is_some());
        assert_eq!(
            active_curated_theme_id(theme.ui_theme, theme.dark_preset, theme.dark_accent_hex),
            theme.id
        );
        assert_eq!(curated_theme_by_id(theme.id), Some(theme));
    }
    let default_app = UiAppearance::default();
    assert_eq!(
        active_curated_theme_id(
            UiTheme::Dark,
            DarkThemePreset::from_preset_str(&default_app.dark_theme.preset),
            &default_app.dark_theme.accent,
        ),
        "linear-charcoal",
        "fresh default appearance must map to Linear Charcoal"
    );

    let defs = vec![
        harness_def(
            "claude-code",
            "Claude Code",
            "available",
            "curated",
            Some(HarnessBrand::Claude),
            None,
        ),
        harness_def(
            "codex",
            "Codex",
            "available",
            "curated",
            Some(HarnessBrand::Codex),
            None,
        ),
        harness_def(
            "opencode",
            "OpenCode",
            "notInstalled",
            "curated",
            Some(HarnessBrand::OpenCode),
            None,
        ),
        harness_def(
            "generic-robot",
            "Generic Robot",
            "unavailable",
            "curated",
            None,
            Some(HarnessUnavailableReason::ObservationOnly),
        ),
        harness_def(
            "missing-binding",
            "Hidden",
            "unavailable",
            "curated",
            None,
            Some(HarnessUnavailableReason::BindingMissing),
        ),
        harness_def("my-acp", "Local ACP", "available", "custom", None, None),
    ];

    let selector_ids: Vec<&str> = default_selector_harnesses(&defs, &[])
        .into_iter()
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(selector_ids, vec!["claude-code", "codex", "my-acp"]);

    let (ready, attention, not_installed) = visible_harnesses_grouped(&defs);
    assert_eq!(ready.len(), 3);
    assert_eq!(attention.len(), 1);
    assert_eq!(not_installed.len(), 1);
    assert!(
        ready
            .iter()
            .chain(attention.iter())
            .chain(not_installed.iter())
            .all(|h| h.id != "missing-binding")
    );
}

#[test]
fn persisted_settings_sqlite_round_trip_contract() {
    let dir = temp_dir("persist");
    let db = dir.join("settings.db");
    let store = SettingsStore::open(&db).expect("open settings store");

    // 1. Curated theme + interface appearance round-trip.
    let obsidian = curated_theme_by_id("obsidian").expect("obsidian theme");
    let mut app = store.ui_appearance().expect("read appearance");
    app.theme = obsidian.ui_theme;
    app.dark_theme.preset = obsidian.dark_preset.as_preset_str().to_owned();
    app.dark_theme.accent = obsidian.dark_accent_hex.to_owned();
    app.light_theme.accent = obsidian.light_accent_hex.to_owned();
    app.font_size = 15;
    app.density = UiDensity::Compact;
    app.conversation_width = ConversationWidth::Wide;
    app.show_context_usage = false;
    app.reduced_motion = true;
    store.set_ui_appearance(app).expect("save appearance");

    // 2. Sidebar enrichment toggles, editor settings, browser, notifications & artifacts.
    let enrich = SidebarEnrichment {
        show_project: false,
        show_device: true,
        show_pr: false,
        show_harness: true,
        show_diff_stats: false,
        show_hover_overview: true,
    };
    store
        .set_sidebar_enrichment(enrich)
        .expect("save sidebar enrichment");

    let mut patch = BTreeMap::new();
    patch.insert("editor.fontSize".into(), json!(16));
    patch.insert("editor.wordWrap".into(), json!(true));
    patch.insert("terminal.fontSize".into(), json!(14));
    store
        .set_editor_settings(&patch)
        .expect("save editor settings");

    store
        .set_browser_preferences(BrowserPreferences {
            show_full_url: true,
            ..BrowserPreferences::default()
        })
        .expect("save browser prefs");
    store
        .set_notification_preference(NotificationPreference::Off)
        .expect("save notification pref");
    store
        .set_artifact_preferences(ArtifactPreferences {
            auto_open_artifacts: false,
        })
        .expect("save artifact prefs");

    drop(store);

    // Reopen SQLite from disk and assert every setting round-tripped faithfully.
    let reopened = SettingsStore::open(&db).expect("reopen settings store");
    let loaded = reopened.ui_appearance().expect("reload appearance");
    assert_eq!(
        active_curated_theme_id(
            loaded.theme,
            DarkThemePreset::from_preset_str(&loaded.dark_theme.preset),
            &loaded.dark_theme.accent,
        ),
        "obsidian"
    );
    assert_eq!(loaded.font_size, 15);
    assert_eq!(loaded.density, UiDensity::Compact);
    assert_eq!(loaded.conversation_width, ConversationWidth::Wide);
    assert!(!loaded.show_context_usage);
    assert!(loaded.reduced_motion);
    assert_eq!(
        reopened
            .sidebar_enrichment()
            .expect("reload sidebar enrichment"),
        enrich
    );
    let ed = reopened.editor_settings().expect("reload editor settings");
    assert_eq!(ed.get("editor.fontSize"), Some(&EditorValue::Int(16)));
    assert_eq!(ed.get("editor.wordWrap"), Some(&EditorValue::Bool(true)));
    assert_eq!(ed.get("terminal.fontSize"), Some(&EditorValue::Int(14)));
    assert!(
        reopened
            .browser_preferences()
            .expect("reload browser prefs")
            .show_full_url
    );
    assert_eq!(
        reopened
            .notification_preference()
            .expect("reload notification pref"),
        NotificationPreference::Off
    );
    assert!(
        !reopened
            .artifact_preferences()
            .expect("reload artifact prefs")
            .auto_open_artifacts
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn harness_readiness_default_consistency_resources_and_modal_dimensions_contracts() {
    let static_sign_in = |cmd: &str, needs_auth: bool| HarnessSignIn {
        command: cmd.into(),
        hint: "Sign in".into(),
        status_check: None,
        offered_methods: needs_auth.then(|| {
            vec![OfferedAuthMethod {
                id: "oauth".into(),
                name: "OAuth".into(),
                description: None,
                kind: OfferedAuthKind::Terminal,
                terminal_args: Vec::new(),
                env_var: None,
            }]
        }),
    };
    let mut agy = harness_def(
        "antigravity",
        "Antigravity",
        "available",
        "curated",
        Some(HarnessBrand::Antigravity),
        None,
    );
    agy.sign_in = Some(static_sign_in("agy login", false));
    let mut codex = harness_def(
        "codex",
        "Codex",
        "available",
        "curated",
        Some(HarnessBrand::Codex),
        None,
    );
    codex.sign_in = Some(static_sign_in("codex login", false));
    let mut pi_auth = harness_def(
        "pi",
        "Pi",
        "available",
        "curated",
        Some(HarnessBrand::Pi),
        None,
    );
    pi_auth.sign_in = Some(static_sign_in("pi", true));
    let claude_missing = harness_def(
        "claude-code",
        "Claude Code",
        "notInstalled",
        "curated",
        Some(HarnessBrand::Claude),
        None,
    );
    let gemini_setup = harness_def(
        "gemini-cli",
        "Gemini CLI",
        "unavailable",
        "curated",
        None,
        Some(HarnessUnavailableReason::ObservationOnly),
    );
    let harnesses = vec![
        agy.clone(),
        codex.clone(),
        claude_missing.clone(),
        gemini_setup.clone(),
    ];

    // S-52: unavailable configured default falls back deterministically to first installed
    // available harness, never jumping to transient selected_harness_id ("codex").
    assert_eq!(
        resolve_displayed_default_harness_id(&harnesses, &[], Some("claude-code"), Some("codex")),
        Some("antigravity")
    );
    assert_eq!(
        resolve_displayed_default_harness_id(&harnesses, &[], Some("codex"), Some("antigravity")),
        Some("codex")
    );
    assert_eq!(
        resolve_displayed_default_harness_id(
            &harnesses,
            &["antigravity".into()],
            Some("antigravity"),
            Some("antigravity"),
        ),
        Some("codex")
    );
    assert_eq!(
        resolve_displayed_default_harness_id(
            &[claude_missing.clone(), gemini_setup.clone()],
            &[],
            Some("claude-code"),
            Some("claude-code"),
        ),
        None
    );

    let usage = ProviderUsageSummaryDto {
        quotas: vec![HarnessQuotaDto {
            harness_id: "antigravity-acp".into(),
            plan: Some("Pro".into()),
            limit_reached: false,
            remaining_credits: None,
            updated_at_ms: 1,
            windows: Vec::new(),
        }],
        providers: Vec::new(),
        updated_at_ms: 1,
    };
    assert_eq!(
        classify_harness_auth(&agy, classify_harness_readiness(&agy), Some(&usage)),
        HarnessAuthDisplay::SignedIn
    );
    assert_eq!(
        classify_harness_auth(&pi_auth, classify_harness_readiness(&pi_auth), Some(&usage)),
        HarnessAuthDisplay::NeedsSignIn
    );
    // W57-P2-5: the model picker shares the Settings readiness classifier; sign-in
    // metadata alone (signed-in agy, empty model list) never shows "Sign in".
    for (harness, loading, expected) in [
        (&agy, false, ModelMenuEmptyState::DefaultModel),
        (&pi_auth, false, ModelMenuEmptyState::NeedsSignIn),
        (&pi_auth, true, ModelMenuEmptyState::Checking),
        (&claude_missing, false, ModelMenuEmptyState::NotInstalled),
    ] {
        assert_eq!(
            ModelMenuEmptyState::classify(Some(harness), loading),
            expected
        );
    }
    assert_eq!(
        ModelMenuEmptyState::DefaultModel.message("Antigravity"),
        "Harness uses its default model."
    );
    assert_eq!(
        summarize_harnesses(&[agy, pi_auth, gemini_setup, claude_missing], &[]),
        HarnessSummaryCounts {
            ready: 1,
            detecting: 0,
            needs_attention: 2,
            not_installed: 1,
        }
    );

    // S-53: CPU clamps -0.0 / sub-0.05 to "0.0%" and process count singularizes "1 proc".
    for (raw, expected) in [
        (-0.0, "0.0%"),
        (-0.01, "0.0%"),
        (0.04, "0.0%"),
        (12.34, "12.3%"),
    ] {
        assert_eq!(format_cpu_percent(raw), expected);
    }
    assert_eq!(format_process_count(0), "0 procs");
    assert_eq!(format_process_count(1), "1 proc");
    assert_eq!(format_process_count(4), "4 procs");

    // S-32 / N7: canonical settings_modal_dimensions bounds.
    assert_eq!(settings_modal_dimensions(1920.0, 1080.0), (1120.0, 907.0));
    assert_eq!(settings_modal_dimensions(800.0, 600.0), (760.0, 560.0));
    assert_eq!(settings_modal_dimensions(2560.0, 1440.0), (1120.0, 920.0));
}
