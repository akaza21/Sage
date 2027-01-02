//! Contract tests for the Settings visual & structural refresh:
//! 1. Harnesses A · Rows default switching (including `NeedsSignIn` default retention), inline
//!    Model/Thinking controls, page-level CLI updates toggle, and Needs attention / Other agents.
//! 2. Calm progressive disclosure & working interactions across Browser, Voice, Passwords
//!    (including visible vault errors and `vault-provider-*` rows), and Remote Hosts
//!    (including outbound `Connection defaults` under Computers).
//! 3. Unified Surface Settings -> Editor: User / `<ProjectName> (Workspace)` scope write routing,
//!    option search, Modified filter (clearing `@modified`), and live code preview.

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::Root;
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_shell::settings::SettingsView;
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

#[gpui::test]
fn harnesses_rows_switch_default_preserve_needs_signin_default_and_disclose_groups(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-settings-harnesses");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        let mut needs_signin = harness(
            "claude-code",
            "Claude Code",
            "available",
            Some("/bin/claude"),
        );
        needs_signin.sign_in = Some(sage_domain::harness::HarnessSignIn {
            command: "claude login".into(),
            hint: "Sign in to Claude Code".into(),
            status_check: None,
            offered_methods: Some(vec![sage_domain::harness::OfferedAuthMethod {
                id: "oauth".into(),
                name: "Sign in with browser".into(),
                description: None,
                kind: sage_domain::harness::OfferedAuthKind::Agent,
                terminal_args: Vec::new(),
                env_var: None,
            }]),
        });
        let mut broken = harness("pi", "Pi", "unavailable", Some("/usr/local/bin/pi"));
        broken.unavailable_reason = Some(HarnessUnavailableReason::VersionTooOld);
        s.harnesses = vec![
            needs_signin,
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

    // P1 #3: Default harness in NeedsSignIn keeps Default state (Model/Thinking inline, NO Make default on itself).
    assert!(vcx.debug_bounds("hc-set-default-claude-code").is_none());
    assert!(vcx.debug_bounds("hc-default-model-dropdown").is_some());
    assert!(vcx.debug_bounds("hc-default-effort-dropdown").is_some());
    assert!(vcx.debug_bounds("harnesses-update-check").is_some());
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
    assert!(vcx.debug_bounds("hc-set-default-claude-code").is_some());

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

    // 2. Passwords: vault errors surface visibly while Import stays collapsed; Manage reveals providers.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Passwords, cx);
    });
    vcx.run_until_parked();
    settings.update(vcx, |v, cx| {
        v.set_passwords_error_for_test("Vault DB unreadable".into(), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("passwords-import-csv").is_none());
    assert!(
        vcx.debug_bounds("passwords-vault-error").is_some(),
        "vault load error must be visible even while Import disclosure is collapsed"
    );
    assert!(vcx.debug_bounds("vault-provider-local").is_none());
    click(vcx, "passwords-import-toggle");
    assert!(vcx.debug_bounds("passwords-import-csv").is_some());
    click(vcx, "passwords-manage-providers");
    assert!(vcx.debug_bounds("vault-provider-local").is_some());

    // 3. Remote hosts: calm Computers + Connection defaults + Sharing; Add host & Review... disclose details.
    settings.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::RemoteHosts, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("remote-form-save").is_none());
    assert!(vcx.debug_bounds("remote-defaults-toggle").is_some());
    click(vcx, "remote-defaults-toggle");
    assert!(vcx.debug_bounds("remote-pref-autoconnect").is_some());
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
fn surface_editor_options_route_user_vs_workspace_writes_and_filter_cleanly(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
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

    // Editor -> unified User / Workspace scope, live preview, search, Modified filter, and write routing.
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
    // Turning off Modified pill also clears `@modified` from the search box.
    editor.update_in(vcx, |e, window, cx| {
        e.set_search_query("@modified", window, cx);
    });
    vcx.run_until_parked();
    click(vcx, "editor-options-modified-filter");
    assert!(!editor.read_with(vcx, |e, cx| e.only_modified(cx)));

    // Workspace-scope write lands ONLY in project layer and never mutates User layer.
    click(vcx, "editor-options-workspace");
    assert!(editor.read_with(vcx, |e, cx| e.is_workspace_scope(cx)));
    editor.update_in(vcx, |e, window, cx| {
        e.set_search_query("final newline", window, cx);
    });
    vcx.run_until_parked();
    assert_eq!(
        editor.read_with(vcx, |e, cx| e.visible_option_keys(cx)),
        vec!["files.insertFinalNewline"]
    );
    click(vcx, "option-toggle-files.insertFinalNewline");
    state.read_with(vcx, |s, _| {
        assert_eq!(
            s.editor_setting_layers
                .project
                .get("files.insertFinalNewline"),
            Some(&sage_workbench_store::EditorValue::Bool(true)),
            "Workspace toggle must write to the project layer"
        );
        assert_ne!(
            s.editor_setting_layers.user.get("files.insertFinalNewline"),
            Some(&sage_workbench_store::EditorValue::Bool(true)),
            "Workspace toggle must not mutate the User layer"
        );
    });
}
