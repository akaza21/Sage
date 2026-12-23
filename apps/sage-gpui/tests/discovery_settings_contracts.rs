//! Black-box contract tests for Discovery & Settings parity in `sage-gpui`.
//!
//! Contracts locked in:
//! 1. `is_settings_visible` gates `SettingsView` observer work strictly to Agent `SettingsModal`
//!    and Editor active `Settings` tab.
//! 2. `visible_harnesses_grouped` partitions harnesses into 4-state readiness groups (`Ready`,
//!    `Needs sign-in or setup`, `Not installed`), hides `BindingMissing` / `development`, and
//!    sorts alphabetically; `parse_multiline_args` preserves arguments containing spaces;
//!    `WORKBENCH_SHORTCUTS` lists `Ctrl+J`/`Cmd+J` and `EDITOR_SHORTCUTS` lists Editor bindings.
//! 3. Data stale-chat cleanup (`StaleChatStore` + `DataCleanupStore`), Archived chat restore/delete,
//!    Browser pinned-app scope/access editing (`PinnedAppStore::update`), and Chats per-harness
//!    title model overrides (`TitlePreferences.model_overrides`) round-trip through real SQLite.

use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_core::TitlePreferences;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{
    HarnessDefinition, HarnessSignIn, HarnessTransport, HarnessUnavailableReason, OfferedAuthKind,
    OfferedAuthMethod,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::settings::{
    EDITOR_SHORTCUTS, HarnessCardState, WORKBENCH_SHORTCUTS, classify_harness_readiness,
    is_settings_visible, join_multiline_args, parse_multiline_args, visible_harnesses_grouped,
};
use sage_gpui::state::{ActiveOverlay, EditorTab, EditorTabKind, WorkbenchState};
use sage_workbench_store::{
    DataCleanupStore, PINNED_APPS_FILE_NAME, PinnedAppAccess, PinnedAppPatch, PinnedAppScope,
    PinnedAppStore, StaleChatStore, stale_scope,
};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-gpui-disc-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn harness_def(
    id: &str,
    name: &str,
    install_state: &str,
    source: &str,
    unavailable_reason: Option<HarnessUnavailableReason>,
    needs_auth: bool,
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
        version: Some("1.0.0".into()),
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason,
        sign_in: needs_auth.then(|| HarnessSignIn {
            command: format!("{id} login"),
            hint: "Sign in".into(),
            status_check: None,
            offered_methods: Some(vec![OfferedAuthMethod {
                id: "login".into(),
                name: "Login".into(),
                description: None,
                kind: OfferedAuthKind::Terminal,
                terminal_args: Vec::new(),
                env_var: None,
            }]),
        }),
        brand: None,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

#[test]
fn harnesses_four_state_grouping_multiline_args_and_shortcuts_contracts() {
    let defs = vec![
        harness_def("pi", "Pi", "available", "curated", None, false),
        harness_def(
            "claude-code",
            "Claude Code",
            "available",
            "curated",
            None,
            false,
        ),
        harness_def(
            "antigravity",
            "Antigravity",
            "available",
            "curated",
            None,
            true,
        ),
        harness_def(
            "codex",
            "Codex",
            "unavailable",
            "curated",
            Some(HarnessUnavailableReason::VersionTooOld),
            false,
        ),
        harness_def(
            "opencode",
            "OpenCode",
            "notInstalled",
            "curated",
            None,
            false,
        ),
        harness_def("dev-only", "Dev", "available", "development", None, false),
        harness_def(
            "ghost",
            "Ghost",
            "unavailable",
            "curated",
            Some(HarnessUnavailableReason::BindingMissing),
            false,
        ),
    ];

    assert_eq!(
        classify_harness_readiness(&defs[0]),
        HarnessCardState::Ready
    );
    assert_eq!(
        classify_harness_readiness(&defs[2]),
        HarnessCardState::NeedsSignIn
    );
    assert_eq!(
        classify_harness_readiness(&defs[3]),
        HarnessCardState::NeedsSetup
    );
    assert_eq!(
        classify_harness_readiness(&defs[4]),
        HarnessCardState::NotInstalled
    );

    let (ready, needs_attention, not_installed) = visible_harnesses_grouped(&defs);
    let ready_ids: Vec<&str> = ready.iter().map(|h| h.id.as_str()).collect();
    let attn_ids: Vec<&str> = needs_attention.iter().map(|h| h.id.as_str()).collect();
    let absent_ids: Vec<&str> = not_installed.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ready_ids, vec!["claude-code", "pi"]);
    assert_eq!(attn_ids, vec!["antigravity", "codex"]);
    assert_eq!(absent_ids, vec!["opencode"]);

    // Multiline custom ACP arguments preserve spaces inside paths.
    let args = vec![
        "--acp".to_owned(),
        "--config=C:\\Program Files\\My Agent\\config.json".to_owned(),
        "--stdio".to_owned(),
    ];
    let joined = join_multiline_args(&args);
    assert_eq!(parse_multiline_args(&format!("\n  {joined} \n\n")), args);

    // Shortcuts expose Ctrl+J / Cmd+J terminal toggle and Editor bindings.
    assert!(
        WORKBENCH_SHORTCUTS
            .iter()
            .any(|(keys, _)| keys.contains("Ctrl+J") || keys.contains("Cmd+J"))
    );
    assert!(
        EDITOR_SHORTCUTS
            .iter()
            .any(|(_, desc)| desc.contains("Save"))
    );
}

#[gpui::test]
fn settings_visibility_gate_contract(cx: &mut TestAppContext) {
    let profile = temp_dir("vis");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, _| s.window_mode = WorkbenchWindowMode::Agent);

    cx.read(|cx| {
        let s = state.read(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert!(
            !is_settings_visible(s),
            "hidden in Agent mode without modal"
        );
    });

    state.update(cx, |s, _| {
        s.overlay = Some(ActiveOverlay::SettingsModal);
    });
    cx.read(|cx| assert!(is_settings_visible(state.read(cx))));

    state.update(cx, |s, _| {
        s.overlay = None;
        s.window_mode = WorkbenchWindowMode::Editor;
        s.editor_tabs = vec![EditorTab {
            id: "settings".into(),
            title: "Settings".into(),
            kind: EditorTabKind::Settings,
        }];
        s.active_editor_tab_id = None;
    });
    cx.read(|cx| assert!(!is_settings_visible(state.read(cx))));

    state.update(cx, |s, _| {
        s.active_editor_tab_id = Some("settings".into());
    });
    cx.read(|cx| assert!(is_settings_visible(state.read(cx))));

    let _ = fs::remove_dir_all(&profile);
}

#[test]
fn settings_data_browser_and_title_model_persistence_contracts() {
    let profile = temp_dir("persist");
    let repo = temp_dir("persist-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("project");

    // 1. Chats per-harness title model overrides persist through SettingsStore.
    let mut prefs = TitlePreferences::default();
    prefs
        .model_overrides
        .insert("claude-code".into(), "claude-haiku-4-5".into());
    runtime
        .settings()
        .set_title_preferences(prefs)
        .expect("save title prefs");
    let loaded_prefs = runtime.settings().title_preferences().expect("load prefs");
    assert_eq!(
        loaded_prefs
            .model_overrides
            .get("claude-code")
            .map(String::as_str),
        Some("claude-haiku-4-5")
    );

    // 2. Browser pinned-app scope/access editing persists through PinnedAppStore::update.
    let (_, apps) = runtime
        .add_pinned_app("Docs", "https://docs.rs", Some(&project.id))
        .expect("add pinned app");
    assert_eq!(apps.len(), 1);
    let app_id = apps[0].id.clone();
    let store =
        PinnedAppStore::open(&profile.join(PINNED_APPS_FILE_NAME)).expect("open pinned store");
    let updated = store
        .update(
            &app_id,
            PinnedAppPatch {
                scope: Some(PinnedAppScope::Global),
                project_id: Some(None),
                agent_access: Some(PinnedAppAccess::Interactive),
                keep_alive: Some(true),
                ..Default::default()
            },
        )
        .expect("update pinned app");
    assert_eq!(updated.scope, PinnedAppScope::Global);
    assert_eq!(updated.agent_access, PinnedAppAccess::Interactive);
    assert!(updated.keep_alive);

    // 3. Data archived chat restore & permanent delete + stale chat count contract.
    let _keep_chat = runtime.create_chat(&project.id).expect("create keep chat");
    let chat_id = runtime.create_chat(&project.id).expect("create chat");
    runtime
        .archive_chat(&project.id, &chat_id)
        .expect("archive chat");
    runtime
        .restore_chat(&project.id, &chat_id)
        .expect("restore archived chat");
    runtime
        .archive_chat(&project.id, &chat_id)
        .expect("re-archive chat");
    runtime
        .delete_archived_chat(&project.id, &chat_id)
        .expect("delete archived chat");

    let now = sage_core::time::now_millis();
    let scope = stale_scope(now - 30 * 24 * 60 * 60 * 1000, now).expect("valid cutoff");
    let count = runtime
        .database()
        .stale_chat_count(scope)
        .expect("count stale");
    assert_eq!(count, 0);
    let outcome = runtime
        .database()
        .clean_up(&project.id, scope)
        .expect("clean up");
    assert_eq!(outcome.deleted, 0);

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}
