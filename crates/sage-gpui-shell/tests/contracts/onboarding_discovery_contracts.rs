//! Black-box contract tests for T3 Code-style discovered-only onboarding,
//! `Settings -> Harnesses` filtering, shared `AddHarnessModal`, and reactive import/install state:
//! 1. Discovered-only filtering & summary counts hide uninstalled / `ObservationOnly` clutter and
//!    auto-expand installers strictly when zero harnesses are discovered.
//! 2. Rendered `Settings -> Harnesses`, `AddHarnessModal` (3 tabs), and `OnboardingView` Steps 2–3
//!    obey discovered-only visibility, zero-found auto-expand, and multi-state import/install events.

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_shell::settings::{
    discovered_harnesses_grouped, installable_missing_harnesses, is_discovered_or_configured,
    should_auto_expand_installer, summarize_harnesses,
};
use sage_gpui_shell::shell::WorkbenchView;
use sage_host_protocol::event::{
    WireHarnessInstallProgress, WireHarnessInstallState, WireSessionImportProgress,
    WireSessionImportState,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::HarnessOverride;

fn fixture_harness(
    id: &str,
    install_state: &str,
    reason: Option<HarnessUnavailableReason>,
    install_cmd: Option<&str>,
) -> HarnessDefinition {
    let mut def: HarnessDefinition = serde_json::from_value(serde_json::json!({
        "id": id,
        "name": id,
        "description": format!("{id} coding agent"),
        "installState": install_state,
        "source": "builtIn",
        "transport": "acp",
        "accountModelDiscovery": false,
        "bindingId": (install_state == "available").then(|| format!("{id}-acp")),
        "accessModes": [],
        "versionChecking": false,
        "installCommand": install_cmd,
    }))
    .unwrap();
    def.unavailable_reason = reason;
    def
}

fn ids<'a>(harnesses: impl IntoIterator<Item = &'a HarnessDefinition>) -> Vec<&'a str> {
    harnesses.into_iter().map(|h| h.id.as_str()).collect()
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(bounds.center(), Modifiers::default());
    settle(vcx);
}

#[test]
fn discovered_only_filtering_omits_uninstalled_and_observation_only_noise() {
    let mixed = [
        fixture_harness(
            "claude-code",
            "available",
            None,
            Some("curl -fsSL https://claude.ai/install.sh | bash"),
        ),
        fixture_harness(
            "codex",
            "notInstalled",
            None,
            Some("npm install -g @openai/codex"),
        ),
        fixture_harness(
            "cursor-agent",
            "unavailable",
            Some(HarnessUnavailableReason::ObservationOnly),
            Some("curl https://cursor.com/install -fsS | bash"),
        ),
        fixture_harness(
            "gemini-cli",
            "notInstalled",
            Some(HarnessUnavailableReason::ObservationOnly),
            Some("npm install -g @google/gemini-cli"),
        ),
    ];

    let (ready, attention) = discovered_harnesses_grouped(&mixed, &[]);
    assert_eq!(ids(ready), ["claude-code"]);
    assert!(attention.is_empty());
    assert_eq!(ids(installable_missing_harnesses(&mixed)), ["codex"]);
    assert!(!should_auto_expand_installer(&mixed, &[]));
    let summary = summarize_harnesses(&mixed, &[]).format_summary();
    assert_eq!(summary, "1 ready");
    assert!(!summary.to_ascii_lowercase().contains("not installed"));

    let none_found = [
        fixture_harness(
            "codex",
            "notInstalled",
            None,
            Some("npm install -g @openai/codex"),
        ),
        fixture_harness(
            "claude-code",
            "notInstalled",
            None,
            Some("curl -fsSL https://claude.ai/install.sh | bash"),
        ),
        fixture_harness(
            "cursor-agent",
            "notInstalled",
            Some(HarnessUnavailableReason::ObservationOnly),
            None,
        ),
    ];
    let (ready0, attention0) = discovered_harnesses_grouped(&none_found, &[]);
    assert!(ready0.is_empty() && attention0.is_empty());
    assert!(should_auto_expand_installer(&none_found, &[]));
    assert_eq!(
        ids(installable_missing_harnesses(&none_found)),
        ["claude-code", "codex"]
    );
    assert_eq!(
        summarize_harnesses(&none_found, &[]).format_summary(),
        "No agents installed yet"
    );

    let custom_override = [HarnessOverride {
        harness_id: "codex".into(),
        binary_path: Some("/opt/bin/codex".into()),
        config_dir: None,
    }];
    assert!(is_discovered_or_configured(
        &none_found[0],
        &custom_override
    ));
    assert!(!should_auto_expand_installer(&none_found, &custom_override));
}

#[gpui::test]
fn settings_and_onboarding_render_strictly_discovered_harnesses_and_auto_expand_on_zero(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let profile = TestTempDir::new("sage-onboarding-discovery");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let mixed = vec![
        fixture_harness(
            "claude-code",
            "available",
            None,
            Some("curl -fsSL https://claude.ai/install.sh | bash"),
        ),
        fixture_harness(
            "codex",
            "notInstalled",
            None,
            Some("npm install -g @openai/codex"),
        ),
        fixture_harness(
            "cursor-agent",
            "unavailable",
            Some(HarnessUnavailableReason::ObservationOnly),
            None,
        ),
        fixture_harness(
            "gemini-cli",
            "notInstalled",
            Some(HarnessUnavailableReason::ObservationOnly),
            None,
        ),
    ];
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(runtime.clone());
        s.harnesses = mixed;
        s
    });
    let (_wb_view, vcx) = cx.add_window_view(|w, cx| WorkbenchView::new(state.clone(), w, cx));
    vcx.simulate_resize(size(px(1280.0), px(860.0)));

    // 1. Settings -> Harnesses renders strictly discovered harnesses & opens shared AddHarnessModal.
    state.update(vcx, |s, cx| {
        s.open_settings_section(SettingsSection::Harnesses, cx);
    });
    settle(vcx);
    assert!(vcx.debug_bounds("hc-row-claude-code").is_some());
    assert!(vcx.debug_bounds("hc-row-codex").is_none());
    assert!(vcx.debug_bounds("hc-row-cursor-agent").is_none());
    assert!(vcx.debug_bounds("hc-row-gemini-cli").is_none());
    assert!(vcx.debug_bounds("settings-empty-installer").is_none());

    click(vcx, "settings-add-harness");
    assert!(vcx.debug_bounds("add-harness-modal").is_some());
    assert!(vcx.debug_bounds("add-harness-tab-install").is_some());
    assert!(vcx.debug_bounds("add-harness-tab-locate").is_some());
    assert!(vcx.debug_bounds("add-harness-tab-custom").is_some());
    assert!(vcx.debug_bounds("ahm-install-codex").is_some());
    assert!(vcx.debug_bounds("ahm-install-cursor-agent").is_none());
    assert!(vcx.debug_bounds("ahm-install-gemini-cli").is_none());
    click(vcx, "add-harness-done");
    assert!(vcx.debug_bounds("add-harness-modal").is_none());

    // 2. Onboarding Step 2 (discovered-only -> zero-found auto-expand) and Step 3 (Import).
    state.update(vcx, |s, cx| s.open_onboarding(cx));
    settle(vcx);
    click(vcx, "onboard-next");
    assert!(
        vcx.debug_bounds("onboard-harness-row-claude-code")
            .is_some()
    );
    assert!(vcx.debug_bounds("onboard-auto-installer-list").is_none());
    assert!(vcx.debug_bounds("onboard-harness-row-codex").is_none());
    assert!(
        vcx.debug_bounds("onboard-harness-row-cursor-agent")
            .is_none()
    );

    click(vcx, "onboard-next");
    assert!(vcx.debug_bounds("onboard-import-list").is_some());
    assert!(vcx.debug_bounds("onboard-import-start").is_some());
    assert!(vcx.debug_bounds("onboard-import-skip").is_some());

    // Zero discovered harnesses auto-expands inline curated installer on Onboarding Step 2.
    state.update(vcx, |s, cx| {
        s.harnesses = vec![
            fixture_harness(
                "claude-code",
                "notInstalled",
                None,
                Some("curl -fsSL https://claude.ai/install.sh | bash"),
            ),
            fixture_harness(
                "codex",
                "notInstalled",
                None,
                Some("npm install -g @openai/codex"),
            ),
            fixture_harness(
                "cursor-agent",
                "notInstalled",
                Some(HarnessUnavailableReason::ObservationOnly),
                None,
            ),
        ];
        cx.notify();
    });
    click(vcx, "onboard-back");
    assert!(vcx.debug_bounds("onboard-auto-installer-list").is_some());
    assert!(
        vcx.debug_bounds("onboard-quick-install-claude-code")
            .is_some()
    );
    assert!(vcx.debug_bounds("onboard-quick-install-codex").is_some());
    assert!(
        vcx.debug_bounds("onboard-quick-install-cursor-agent")
            .is_none()
    );

    // 3. Multi-state background import & harness install progress events update state cleanly.
    state.update(vcx, |s, cx| {
        s.handle_backend_event(
            BackendEvent::SessionImportProgress(WireSessionImportProgress {
                job_id: "job-1".into(),
                state: WireSessionImportState::Running,
                total_discovered: 10,
                imported: 4,
                current_harness: Some("claude-code".into()),
                current_title: Some("Fix parser".into()),
                ..Default::default()
            }),
            cx,
        );
        assert!(s.session_import.is_running());
        s.handle_backend_event(
            BackendEvent::SessionImportProgress(WireSessionImportProgress {
                job_id: "job-1".into(),
                state: WireSessionImportState::Completed,
                total_discovered: 10,
                imported: 10,
                ..Default::default()
            }),
            cx,
        );
        assert!(!s.session_import.is_running());
        s.handle_backend_event(
            BackendEvent::HarnessInstallProgress(WireHarnessInstallProgress {
                install_id: "inst-1".into(),
                harness_id: "codex".into(),
                state: WireHarnessInstallState::Running,
                output_tail: "added 1 package".into(),
                error: None,
            }),
            cx,
        );
        assert!(s.session_import.is_installing_harness("codex"));
    });
    runtime.shutdown_background_workers();
}
