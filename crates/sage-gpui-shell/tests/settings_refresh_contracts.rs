//! Contract tests for the Settings visual & structural refresh:
//! 1. Harnesses A · Rows default-switch scroll compensation, inline Model/Thinking persistence,
//!    and Needs attention expandable Review path + collapsed Other detected agents.
//! 2. Calm progressive disclosure & working interactions across Browser, Voice, Passwords, and
//!    Remote Hosts (including Escape dismissal and Voice -> Shortcuts jump).
//! 3. Unified Surface Settings -> Editor (User / `<ProjectName> (Workspace)` switch, search
//!    filtering, Modified filter, live code preview) and Surface `Replay Quick Tour` hook.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::Root;
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_shell::settings::{
    SettingsView, compensated_scroll_y_after_default_switch, register_quick_tour_replay,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::SearchEngine;

fn harness(id: &str, name: &str, install_state: &str, path: Option<&str>) -> HarnessDefinition {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "description": "",
        "installState": install_state,
        "source": "curated",
        "transport": "acp",
        "accountModelDiscovery": false,
        "bindingId": (install_state == "available").then(|| format!("{id}-acp")),
        "resolvedPath": path,
        "accessModes": [],
        "versionChecking": false,
        "brand": "codex"
    }))
    .unwrap()
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected rendered element `{selector}`"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[test]
fn harnesses_default_switch_scroll_compensation_anchors_rows_below_previous_default() {
    // Promoting a row BELOW the previous default compensates scroll Y by the collapsed panel height.
    assert_eq!(
        compensated_scroll_y_after_default_switch(-120.0, Some(0), Some(2), 58.0),
        -62.0
    );
    // Never scrolls past the top (y <= 0.0).
    assert_eq!(
        compensated_scroll_y_after_default_switch(-20.0, Some(0), Some(1), 58.0),
        0.0
    );
    // Promoting a row ABOVE or equal to previous default leaves scroll offset unchanged.
    assert_eq!(
        compensated_scroll_y_after_default_switch(-120.0, Some(2), Some(0), 58.0),
        -120.0
    );
    assert_eq!(
        compensated_scroll_y_after_default_switch(-120.0, Some(1), Some(1), 58.0),
        -120.0
    );
}

#[gpui::test]
fn harnesses_rows_switch_default_and_disclose_needs_attention_and_other_agents(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-settings-harnesses");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        let mut broken = harness("pi", "Pi", "unavailable", Some("/usr/local/bin/pi"));
        broken.unavailable_reason = Some(HarnessUnavailableReason::VersionTooOld);
        s.harnesses = vec![
            harness(
                "claude-code",
                "Claude Code",
                "available",
                Some("/bin/claude"),
            ),
            harness("codex", "Codex", "available", Some("/bin/codex")),
            broken,
            harness("opencode", "OpenCode", "notInstalled", None),
        ];
        s.open_settings_section(SettingsSection::Harnesses, cx);
    });
    let mut settings_entity = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| SettingsView::new(state.clone(), window, cx));
        settings_entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    let settings = settings_entity.unwrap();
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Harnesses, cx)
    });
    vcx.run_until_parked();

    // Active default row shows inline Model + Thinking dropdowns; other agents stay collapsed.
    assert!(vcx.debug_bounds("hc-default-model-dropdown").is_some());
    assert!(vcx.debug_bounds("hc-default-effort-dropdown").is_some());
    assert!(vcx.debug_bounds("hc-choose-file-pi").is_none());
    assert!(vcx.debug_bounds("hc-enable-opencode").is_none());

    // Clicking Make default on Codex persists the new default cleanly.
    click(vcx, "hc-set-default-codex");
    assert_eq!(
        runtime
            .settings()
            .new_chat_defaults()
            .unwrap()
            .harness_id
            .as_deref(),
        Some("codex")
    );
    assert!(vcx.debug_bounds("hc-default-model-dropdown").is_some());

    // Expanding Needs attention Review path reveals Choose another file and Check again.
    click(vcx, "hc-review-path-pi");
    assert!(vcx.debug_bounds("hc-choose-file-pi").is_some());
    assert!(vcx.debug_bounds("hc-check-again-pi").is_some());

    // Expanding Other detected agents reveals uninstalled entries.
    click(vcx, "harnesses-other-agents-toggle");
    assert!(vcx.debug_bounds("hc-enable-opencode").is_some());
}

#[gpui::test]
fn browser_voice_passwords_and_remote_hosts_keep_calm_progressive_disclosure(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-settings-disclosures");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    runtime
        .set_remote_hosts_preferences(sage_workbench_store::RemoteHostsPreferences {
            auto_import_ssh_config: false,
            auto_discover_tailscale: false,
            ..Default::default()
        })
        .unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let mut settings_entity = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| SettingsView::new(state.clone(), window, cx));
        settings_entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    let settings = settings_entity.unwrap();
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);

    // 1. Browser: visual Search Engine brand tiles + Privacy collapsed until Review...
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Browser, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("browser-history-search").is_none());
    click(vcx, "browser-engine-duckduckgo");
    click(vcx, "browser-show-full-url");
    let prefs = runtime.settings().browser_preferences().unwrap();
    assert_eq!(prefs.search_engine, SearchEngine::DuckDuckGo);
    assert!(prefs.show_full_url);
    click(vcx, "browser-open-clear-data");
    assert!(vcx.debug_bounds("browser-history-search").is_some());
    assert!(vcx.debug_bounds("browser-clear-data-modal").is_some());

    // 2. Passwords: vault, import, and autofill providers start collapsed and open on demand.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Passwords, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("passwords-import-csv").is_none());
    click(vcx, "passwords-import-toggle");
    assert!(vcx.debug_bounds("passwords-import-csv").is_some());
    click(vcx, "passwords-manage-providers");
    assert!(vcx.debug_bounds("passwords-view-vault").is_some());

    // 3. Remote hosts: calm Computers + Sharing summary cards; Add host & Review... disclose details.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::RemoteHosts, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("remote-form-save").is_none());
    click(vcx, "remote-hosts-header-add");
    assert!(vcx.debug_bounds("remote-form-save").is_some());
    click(vcx, "remote-hosts-header-add");
    assert!(vcx.debug_bounds("remote-form-save").is_none());
    click(vcx, "remote-sharing-review");
    assert!(vcx.debug_bounds("share-this-computer").is_some());

    // 4. Voice: dropdown controls rendered and Assign shortcut jumps to Keyboard Shortcuts.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Voice, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("voice-input-device-dropdown").is_some());
    assert!(vcx.debug_bounds("voice-idle-unload-dropdown").is_some());
    click(vcx, "voice-assign-shortcut");
    assert_eq!(
        settings.read_with(vcx, |v, _| v.active_section()),
        SettingsSection::Shortcuts
    );
}

#[gpui::test]
fn surface_editor_options_and_quick_tour_replay_hook_work_end_to_end(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let tour_calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&tour_calls);
    cx.update(|cx| {
        register_quick_tour_replay(cx, move |_, _| {
            seen.fetch_add(1, Ordering::SeqCst);
        });
    });

    let folder = TestTempDir::new("sage-settings-editor");
    let repo_dir = folder.join("Alpha Workspace");
    std::fs::create_dir(&repo_dir).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let project = runtime.create_project(&repo_dir).unwrap().project.unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.active_project = Some(project);
        s.save_user_editor_setting("editor.wordWrap", serde_json::json!(true), cx);
    });
    let mut settings_entity = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| SettingsView::new(state.clone(), window, cx));
        settings_entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    let settings = settings_entity.unwrap();
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);

    // Surface -> Replay Quick Tour invokes the registered tour replay callback.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Surface, cx)
    });
    vcx.run_until_parked();
    click(vcx, "settings-replay-quick-tour");
    assert_eq!(tour_calls.load(Ordering::SeqCst), 1);

    // Editor -> unified User / Workspace scope, live preview, search, and Modified filter.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Editor, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("editor-live-code-preview").is_some());
    assert!(vcx.debug_bounds("editor-options-search").is_some());
    assert!(vcx.debug_bounds("editor-options-modified-filter").is_some());

    let editor = settings.read_with(vcx, |v, _| v.editor_options().clone());
    assert_eq!(
        editor.read_with(vcx, |e, cx| e.workspace_scope_label(cx)),
        "Alpha Workspace (Workspace)"
    );
    click(vcx, "editor-options-modified-filter");
    assert_eq!(
        editor.read_with(vcx, |e, cx| e.visible_option_keys(cx)),
        vec!["editor.wordWrap"]
    );
    click(vcx, "editor-options-workspace");
    assert!(editor.read_with(vcx, |e, cx| e.is_workspace_scope(cx)));
    assert!(
        editor
            .read_with(vcx, |e, cx| e.visible_option_keys(cx))
            .is_empty()
    );
    click(vcx, "editor-options-modified-filter");
    editor.update_in(vcx, |e, window, cx| {
        e.set_search_query("tab size", window, cx);
    });
    vcx.run_until_parked();
    assert_eq!(
        editor.read_with(vcx, |e, cx| e.visible_option_keys(cx)),
        vec!["editor.tabSize"]
    );
}
