use std::{fs, path::Path, path::PathBuf, sync::Arc};

use sage_acp_core::{
    AvailableCommand, CommandDispatch as Disp, CommandPanel, CommandSource as Src, CustomAcpAgent,
    DiscoverySource as Ds, InstalledHarness,
};
use sage_acp_service::{BindingRegistry, CodexAdmissionRefusal};
use sage_acp_store::SIMULATOR_ID;
use sage_binding_acp::StandardAcpBindingSource;
use sage_binding_codex::CodexBindingRegistration;
use sage_core::error::AppError;
use sage_domain::harness::{
    HarnessBinarySource, HarnessBrand, HarnessDefinition, HarnessInstallState as State,
    HarnessTransport, HarnessUnavailableReason as Reason, ModelOption,
};
use sage_harness_catalog::{
    HarnessCatalog, PublishedRelease, record_draft_commands, update_sources,
};
use sage_test_support::temp_dir::TestTempDir;
use sage_workbench_store::{HarnessCatalogRestore as Restore, SettingsStore};

fn by_id(defs: &[HarnessDefinition], id: &str) -> HarnessDefinition {
    defs.iter().find(|d| d.id == id).unwrap().clone()
}

fn new_catalog() -> (Arc<BindingRegistry>, HarnessCatalog) {
    let reg = Arc::new(BindingRegistry::with_codex(
        CodexBindingRegistration::unavailable_for_test(),
    ));
    (Arc::clone(&reg), HarnessCatalog::with_registry(reg))
}

fn item(id: &'static str, executable: PathBuf, ver: Option<&str>) -> InstalledHarness {
    InstalledHarness {
        id,
        executable,
        version: ver.map(Into::into),
    }
}

fn discover(cat: &HarnessCatalog, items: Vec<InstalledHarness>) {
    cat.apply_discovery_with_sources(items.into_iter().map(|h| (h, Ds::Path)).collect());
}

fn write_file(path: &Path, body: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

#[test]
fn catalog_order_wire_projection_redaction_and_onboarding_separation() {
    let (_, cat) = new_catalog();
    let p = if cfg!(windows) {
        r"\\?\C:\private-sentinel\claude.exe"
    } else {
        "/private-sentinel/bin/claude"
    };
    let h = item(
        "claude-code",
        p.into(),
        Some(r"C:\private-sentinel\x 2.1.320"),
    );
    cat.apply_presence_with_sources(vec![(h, Ds::Override)]);
    let defs = cat.definitions();
    let ids: Vec<_> = defs.iter().map(|d| d.id.as_str()).collect();
    let want = [
        "codex",
        "pi",
        "gemini-cli",
        "opencode",
        "cursor-agent",
        "claude-code",
        "antigravity",
        "oh-my-pi",
    ];
    assert_eq!(ids, want);
    for d in &defs {
        assert_eq!(d.transport, HarnessTransport::Acp);
        d.validate_transport_contract().unwrap();
        let shown_as_unsupported = d.unavailable_reason == Some(Reason::ObservationOnly);
        assert_eq!(shown_as_unsupported, d.binding_id.is_none(), "{}", d.id);
    }
    let codex = serde_json::to_value(by_id(&defs, "codex")).unwrap();
    assert_eq!(codex["transport"], "acp");
    assert_eq!(codex["bindingId"], "codex-app-server");
    assert_eq!(codex["accountModelDiscovery"], true);
    assert_eq!(codex["requiresProjectRoot"], true);
    let c = by_id(&defs, "claude-code");
    assert_eq!(c.brand, Some(HarnessBrand::Claude));
    assert_eq!(c.version.as_deref(), Some("2.1.320"));
    assert!(c.resolved_path.is_none() && c.binary_source.is_none());
    assert!(c.install_command.is_none() && c.config_dir_env_var.is_none());
    assert!(
        !serde_json::to_string(&defs)
            .unwrap()
            .contains("private-sentinel")
    );
    let ob = by_id(&cat.onboarding_definitions(), "claude-code");
    assert_eq!(ob.binary_source, Some(HarnessBinarySource::Override));
    assert_eq!(ob.config_dir_env_var.as_deref(), Some("CLAUDE_CONFIG_DIR"));
    assert!(ob.install_command.is_some());
    if cfg!(windows) {
        assert_eq!(
            ob.resolved_path.as_deref(),
            Some(r"C:\private-sentinel\claude.exe")
        );
    }
}

#[test]
fn discovery_lifecycle_install_state_parity_and_version_floor_refusal() {
    let dir = TestTempDir::new("sage-cat-life");
    let bin = dir.join(if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    });
    write_file(&bin, b"claude");
    let (_, cat) = new_catalog();
    assert_eq!(cat.install_state_of("claude-code"), Some(State::Detecting));
    assert_eq!(cat.install_state_of("not-a-harness"), None);
    let claude = item("claude-code", bin, Some("2.1.250"));
    let cursor = item("cursor-agent", dir.join("cursor-agent"), None);
    let pending_claude = item("claude-code", claude.executable.clone(), None);
    cat.apply_presence(vec![pending_claude, cursor.clone()]);
    assert!(by_id(&cat.definitions(), "claude-code").version_checking);
    assert!(by_id(&cat.definitions(), "cursor-agent").version_checking);
    cat.apply_probed_with_source(&claude, Ds::Path);
    assert!(!by_id(&cat.definitions(), "claude-code").version_checking);
    assert!(by_id(&cat.definitions(), "cursor-agent").version_checking);
    discover(&cat, vec![claude.clone(), cursor]);
    let defs = cat.definitions();
    for d in &defs {
        assert_eq!(
            cat.install_state_of(&d.id).map(State::as_str),
            Some(d.install_state.as_str())
        );
    }
    let c = by_id(&defs, "claude-code");
    assert_eq!(c.install_state, "unavailable");
    assert_eq!(c.unavailable_reason, Some(Reason::VersionTooOld));
    assert!(c.description.contains("Requires 2.1.300 or newer."));
    cat.apply_presence(vec![item("claude-code", claude.executable, None)]);
    let kept = by_id(&cat.definitions(), "claude-code");
    assert!(!kept.version_checking && kept.version.as_deref() == Some("2.1.250"));
}

#[test]
fn custom_acp_lifecycle_and_persisted_binding_restoration() {
    let dir = TestTempDir::new("sage-cat-custom");
    let exe = dir.join("agent.exe");
    sage_binding_acp::write_test_executable(&exe, b"agent");
    let make = |id: &str, p: &Path| CustomAcpAgent {
        id: id.into(),
        name: "Team agent".into(),
        executable: p.to_string_lossy().into_owned(),
        args: vec![],
        saved_env_names: vec!["TEAM_TOKEN".into()],
    };
    let (reg, cat) = new_catalog();
    discover(&cat, vec![]);
    let absent = dir.join("missing.exe");
    reg.apply_custom_acp_agents(&[make("custom-acp-12", &absent), make("custom-acp-1", &exe)]);
    reg.custom_acp("custom-acp-1")
        .unwrap()
        .record_sign_in("Team sign-in.");
    let defs = cat.definitions();
    let custom: Vec<_> = defs.iter().filter(|d| d.source == "custom").collect();
    assert_eq!(custom.len(), 2);
    assert_eq!(custom[0].id, "custom-acp-1");
    assert_eq!(custom[0].install_state, "available");
    assert_eq!(custom[0].sign_in.as_ref().unwrap().hint, "Team sign-in.");
    assert_eq!(custom[1].id, "custom-acp-12");
    assert_eq!(custom[1].install_state, "unavailable");
    assert!(custom[1].unavailable_reason.is_some());
    reg.apply_custom_acp_agents(&[make("custom-acp-5", &exe)]);
    assert_eq!(cat.install_state_of("custom-acp-1"), None);
    assert_eq!(cat.install_state_of("custom-acp-5"), Some(State::Available));
    let binding = reg.custom_acp("custom-acp-5").unwrap().admitted().unwrap();
    assert_eq!(
        binding.binding_digest_hex(),
        "a5c4646bade8f3a124910e10c216a8ea534c71ba1d2105d084bdc1cca47e1a7f",
        "chats saved under this agent before the update still continue"
    );
    let mut restored = Restore::definitions(&cat);
    for b in [
        sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID,
        sage_binding_claude::LEGACY_CLAUDE_BINDING_ID,
    ] {
        assert_eq!(
            Restore::restore_binding(&cat, b, &mut restored),
            "claude-code"
        );
        assert_eq!(
            Restore::harness_serving_binding(&cat, b).as_deref(),
            Some("claude-code")
        );
    }
    let m = Restore::restore_binding(&cat, "retired-binding", &mut restored);
    assert_eq!(m, "unavailable-binding:retired-binding");
    assert_eq!(
        by_id(&restored, &m).unavailable_reason,
        Some(Reason::BindingMissing)
    );
}

#[test]
fn model_listing_digest_gate_and_codex_drift_invalidation() {
    let dir = TestTempDir::new("sage-cat-models");
    let exe = dir.join("codex.bin");
    write_file(&exe, b"observed-codex");
    let reg = CodexBindingRegistration::unavailable_for_test();
    let binding = reg
        .authenticate_observed(exe.clone(), "codex-cli 0.167.1".into(), None)
        .unwrap();
    let cat = HarnessCatalog::with_registry(Arc::new(BindingRegistry::with_codex(reg.clone())));
    cat.apply_presence(vec![]);
    let unknown = |id| matches!(cat.models(id), Err(AppError::UnknownHarness(_)));
    assert!(unknown("unknown") && unknown(SIMULATOR_ID));
    let listed = reg.model_catalog();
    let models = || {
        vec![ModelOption {
            id: "gpt-6.1-sol".into(),
            name: "GPT-6.1-Sol".into(),
            description: None,
            is_default: Some(true),
            context_window: None,
            effort_levels: Some(vec!["low".into()]),
        }]
    };
    listed.refresh(listed.generation(), [0; 32], Some(models()));
    assert!(cat.known_models("codex").unwrap().is_empty());
    listed.refresh(
        listed.generation(),
        binding.binding_digest(),
        Some(models()),
    );
    assert_eq!(cat.known_models("codex").unwrap()[0].id, "gpt-6.1-sol");
    let asks_to_sign_in = || {
        by_id(&cat.definitions(), "codex")
            .sign_in
            .as_ref()
            .is_some_and(|sign_in| sign_in.offered_methods.is_some())
    };
    assert!(!asks_to_sign_in());
    listed.refresh(listed.generation(), binding.binding_digest(), None);
    assert!(asks_to_sign_in());
    listed.refresh(
        listed.generation(),
        binding.binding_digest(),
        Some(models()),
    );
    assert!(!asks_to_sign_in());
    write_file(&exe, b"changed-codex");
    assert_eq!(
        cat.refresh_codex_registration(),
        Err(CodexAdmissionRefusal::Drift)
    );
    assert_ne!(
        by_id(&cat.definitions(), "codex").install_state,
        "available"
    );
    assert!(cat.models("codex").unwrap().is_empty());
}

#[test]
fn draft_commands_version_gates_filtering_and_project_fallback() {
    let dir = TestTempDir::new("sage-cat-drafts");
    let settings = SettingsStore::open(&dir.join("settings.sqlite")).unwrap();
    let (_, cat) = new_catalog();
    for (ver, want) in [
        (None, &["fast"][..]),
        (Some("2.1.151"), &["fast", "agents"]),
        (Some("2.1.330"), &["fast"]),
    ] {
        discover(&cat, vec![item("claude-code", dir.join("claude"), ver)]);
        assert_eq!(cat.draft_builtin_commands("claude-code"), want);
    }
    let names = |rows: &[serde_json::Value]| {
        rows.iter()
            .filter_map(|r| r["name"].as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&cat.draft_commands(&settings, "claude-code", Some("p1"))),
        ["fast"]
    );
    assert!(
        cat.draft_commands(&settings, "codex", Some("p1"))
            .is_empty()
    );
    assert!(cat.draft_builtin_commands("missing").is_empty());
    let c = |n, s, d| AvailableCommand::new(n, "desc", None, s, d).unwrap();
    let reported = [
        c("review-pr", Src::Skill, Disp::Skill { path: "/s".into() }),
        c("deploy:ship", Src::Plugin, Disp::Prompt),
        c("compact", Src::Builtin, Disp::Action),
        c("status", Src::Builtin, Disp::Panel(CommandPanel::Status)),
        c("review", Src::Builtin, Disp::Prompt),
    ];
    let rec =
        |cmds: &[AvailableCommand]| record_draft_commands(&settings, "codex", Some("p1"), cmds);
    assert!(rec(&reported) && !rec(&reported) && !rec(&[]));
    let rows = cat.draft_commands(&settings, "codex", Some("p1"));
    assert_eq!(names(&rows), ["review-pr", "deploy:ship"]);
    assert!(rows[0].get("sourceInfo").is_none());
    assert_eq!(
        names(&cat.draft_commands(&settings, "codex", None)),
        ["review-pr", "deploy:ship"]
    );
}

#[test]
fn update_sources_and_published_release_epoch_and_retry_semantics() {
    let dir = TestTempDir::new("sage-cat-updates");
    let (shim, unowned) = (dir.join("npm/codex.cmd"), dir.join("bin/codex"));
    write_file(&shim, b"");
    write_file(
        &dir.join("npm/node_modules/@openai/codex/package.json"),
        b"{}",
    );
    write_file(&unowned, b"");
    let found = update_sources(&[item("codex", shim.clone(), Some("0.167.1"))]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].harness_id, "codex");
    assert_eq!(found[0].package(), "@openai/codex");
    let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
    assert_eq!(
        found[0].command(),
        format!("{npm} install -g @openai/codex@latest")
    );
    let package = dir.join("npm/node_modules/@anthropic-ai/claude-code");
    let native = package.join("bin/claude.exe");
    write_file(&native, b"");
    write_file(&package.join("package.json"), b"{}");
    let claude =
        |executable: &Path| update_sources(&[item("claude-code", executable.into(), None)]);
    assert!(claude(&native).is_empty(), "pnpm keeps no launcher there");
    write_file(&dir.join("npm/claude.cmd"), b"");
    assert_eq!(
        claude(&native)[0].command(),
        format!("{npm} install -g @anthropic-ai/claude-code@latest")
    );
    assert!(
        update_sources(&[
            item("codex", unowned, None),
            item("cursor-agent", shim.clone(), None)
        ])
        .is_empty()
    );
    let (_, cat) = new_catalog();
    discover(&cat, vec![item("codex", shim, Some("0.167.1"))]);
    let rel = || {
        vec![PublishedRelease {
            harness_id: "codex",
            version: "0.168.0".into(),
            command: "npm install -g @openai/codex@latest".into(),
        }]
    };
    assert!(cat.begin_update_check(&[]).is_none());
    let stale = cat.begin_update_check(&["codex"]).unwrap();
    assert!(
        cat.begin_update_check(&["codex"]).is_none() && cat.update_check_live(stale, || true)()
    );
    cat.forget_published_releases();
    assert!(!cat.update_check_live(stale, || true)());
    let active = cat.begin_update_check(&["codex"]).unwrap();
    cat.finish_update_check(stale, Some(rel()));
    assert!(cat.definitions()[0].update.is_none());
    cat.finish_update_check(active, None);
    let retry = cat.begin_update_check(&["codex"]).unwrap();
    cat.finish_update_check(retry, Some(rel()));
    let codex = &cat.definitions()[0];
    assert_eq!(codex.latest_version.as_deref(), Some("0.168.0"));
    assert_eq!(codex.update.as_ref().unwrap().latest_version, "0.168.0");
}

#[test]
fn native_claude_executable_resolution() {
    let dir = TestTempDir::new("sage-cat-claude-cli");
    let (_, cat) = new_catalog();
    #[cfg(windows)]
    {
        let native = dir.join("claude.exe");
        let shim = dir.join("claude.cmd");
        write_file(&native, b"fixture");
        write_file(&shim, b"fixture");
        cat.apply_presence(vec![item("claude-code", native.clone(), None)]);
        assert_eq!(cat.claude_cli_path(), native.canonicalize().ok());
        cat.apply_presence(vec![item("claude-code", shim, None)]);
        assert_eq!(cat.claude_cli_path(), None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let binary = dir.join(".local/share/claude/versions/2.1.319");
        let launcher = dir.join(".local/bin/claude");
        write_file(&binary, b"#!/bin/sh\necho 2.1.319\n");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        symlink("../share/claude/versions/2.1.319", &launcher).unwrap();
        cat.apply_presence(vec![item("claude-code", launcher, Some("2.1.319"))]);
        assert_eq!(cat.claude_cli_path(), Some(binary));
    }
}

#[test]
fn phase_one_presence_stays_detecting_and_version_cache_persists_valid_entries() {
    let dir = TestTempDir::new("sage-cat-phase1");
    let bin = dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    write_file(&bin, b"agy-binary-v1");
    let (_, cat) = new_catalog();
    // Phase 1 presence with unprobed version must stay "detecting" rather than flashing "unavailable".
    cat.apply_presence(vec![item("antigravity", bin.clone(), None)]);
    let agy = by_id(&cat.definitions(), "antigravity");
    assert_eq!(agy.install_state, "detecting");
    assert!(agy.version_checking);
    assert!(agy.unavailable_reason.is_none());

    // Persisted DisplayVersionCache serves unchanged (path, len, mtime) without spawning binary
    // and invalidates when file length/mtime changes.
    let cache_path = dir.join("harness-versions.json");
    let meta = fs::metadata(&bin).unwrap();
    let modified_ms = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let canonical = fs::canonicalize(&bin).unwrap();
    let payload = serde_json::json!([{
        "canonical_path": canonical.to_string_lossy(),
        "byte_len": meta.len(),
        "modified_ms": modified_ms,
        "version": "1.5.30",
    }]);
    fs::write(&cache_path, payload.to_string()).unwrap();

    let cache = sage_acp_core::DisplayVersionCache::open_persisted(cache_path.clone());
    let enriched = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &[(item("antigravity", bin.clone(), None), Ds::Path)],
        &cache,
        |_| {},
    );
    assert_eq!(enriched[0].0.version.as_deref(), Some("1.5.30"));

    // Mutate binary bytes -> persisted entry must be invalidated rather than returning stale version.
    write_file(&bin, b"agy-binary-v2-longer-payload");
    let reloaded = sage_acp_core::DisplayVersionCache::open_persisted(cache_path);
    let after_mutate = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &[(item("antigravity", bin, None), Ds::Path)],
        &reloaded,
        |_| {},
    );
    assert_ne!(after_mutate[0].0.version.as_deref(), Some("1.5.30"));
}

#[test]
fn opencode_native_binary_admission_contract() {
    let dir = TestTempDir::new("sage-cat-shims");
    let opencode_bin = dir.join(if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    });
    write_file(&opencode_bin, b"native-opencode-binary");
    let reg = sage_binding_acp::OpenCodeBindingRegistration::startup();
    reg.apply_discovery(Some(&item("opencode", opencode_bin, Some("1.18.21"))));
    assert!(
        reg.is_available(),
        "OpenCode must admit native opencode executable directly"
    );
}

#[test]
fn h3_unified_minimum_version_floors_and_below_floor_catalog_surface() {
    // H3: ONE unified floor table across curated harnesses.
    for (id, expected_floor, expected_cmd_part) in [
        ("codex", "0.167.0", "@openai/codex"),
        ("claude-code", "2.1.300", "claude update"),
        ("pi", "1.5.0", "pi-coding-agent"),
        ("antigravity", "1.5.1", "antigravity"),
    ] {
        assert_eq!(
            sage_acp_core::minimum_harness_version(id),
            Some(expected_floor),
            "{id}"
        );
        assert!(
            sage_acp_core::harness_update_command(id)
                .is_some_and(|c| c.contains(expected_cmd_part)),
            "{id} update command missing"
        );
    }

    // H3: Pi below 1.5.0 surfaces `VersionTooOld` + `minimum_version` via `BindingRecord::refused_below()`.
    let dir = TestTempDir::new("sage-cat-h3");
    let pi_entry = dir.join("pi.js");
    let node_bin = dir.join("node.exe");
    write_file(&pi_entry, b"pi");
    write_file(&node_bin, b"node");
    let (reg, cat) = new_catalog();
    let codex_bin = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
    write_file(&codex_bin, b"observed-old-codex");
    discover(
        &cat,
        vec![item("codex", codex_bin, Some("codex-cli 0.146.0"))],
    );
    reg.pi_admission()
        .apply_discovery(sage_acp_core::PiLaunchDiscovery::Present(Box::new(
            sage_acp_core::DiscoveredPiLaunch {
                entrypoint_path: pi_entry,
                entrypoint_sha256: "a".repeat(64),
                package_version: "1.4.0".into(),
                node_engine: ">=20.0.0".into(),
                node_path: node_bin,
                node_sha256: "b".repeat(64),
                node_version: "22.0.0".into(),
            },
        )));
    let defs = cat.definitions();
    let pi_def = by_id(&defs, "pi");
    assert_eq!(pi_def.unavailable_reason, Some(Reason::VersionTooOld));
    assert_eq!(pi_def.minimum_version.as_deref(), Some("1.5.0"));
    assert!(pi_def.description.contains("Requires 1.5.0 or newer."));
    assert!(
        pi_def
            .update_command
            .as_deref()
            .is_some_and(|c| c.contains("pi-coding-agent"))
    );

    // H3: Codex below 0.167.0 surfaces `VersionTooOld` + `minimum_version` loudly in catalog.
    let codex_def = by_id(&defs, "codex");
    assert_eq!(codex_def.unavailable_reason, Some(Reason::VersionTooOld));
    assert_eq!(codex_def.minimum_version.as_deref(), Some("0.167.0"));
    assert!(codex_def.description.contains("Requires 0.167.0 or newer."));
    assert!(
        codex_def
            .update_command
            .as_deref()
            .is_some_and(|c| c.contains("@openai/codex"))
    );
}

#[test]
fn catalog_revision_and_probe_fingerprint_track_discovery_and_overrides() {
    let (_, cat) = new_catalog();
    let rev0 = cat.revision();
    let dir = TestTempDir::new("sage-cat-rev");
    let bin = dir.join("codex");
    write_file(&bin, b"codex");

    discover(&cat, vec![item("codex", bin.clone(), Some("0.170.0"))]);
    let rev1 = cat.revision();
    assert!(rev1 > rev0);
    let fp1 = cat.probe_fingerprint("codex").unwrap();
    assert_eq!(fp1.version.as_deref(), Some("0.170.0"));
    assert_eq!(fp1.config_dir, None);

    cat.apply_overrides([("codex".into(), "/tmp/custom-codex".into())].into());
    let rev2 = cat.revision();
    assert!(rev2 > rev1);
    let fp2 = cat.probe_fingerprint("codex").unwrap();
    assert_eq!(fp2.config_dir.as_deref(), Some("/tmp/custom-codex"));
    assert_ne!(fp1.scope_key, fp2.scope_key);

    cat.invalidate_probe_caches();
    let rev3 = cat.revision();
    assert!(rev3 > rev2);
    let fp3 = cat.probe_fingerprint("codex").unwrap();
    assert_ne!(fp2.scope_key, fp3.scope_key);
}

#[test]
fn catalog_commands_are_windows_safe_and_never_bypass_execution_policy() {
    let dir = TestTempDir::new("sage-cat-win-cmd");
    let (_, cat) = new_catalog();
    let claude_exe = dir.join(if cfg!(windows) {
        "Program Files/claude.exe"
    } else {
        "bin/claude"
    });
    write_file(&claude_exe, b"claude");
    discover(
        &cat,
        vec![item("claude-code", claude_exe.clone(), Some("2.1.320"))],
    );

    for def in cat.onboarding_definitions() {
        for cmd in [
            def.install_command.as_deref(),
            def.update_command.as_deref(),
            def.sign_in.as_ref().map(|s| s.command.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            assert!(
                !cmd.to_ascii_lowercase().contains("executionpolicy"),
                "harness {} command bypassed execution policy: {cmd}",
                def.id
            );
        }
    }
    let codex = by_id(&cat.onboarding_definitions(), "codex");
    let claude = by_id(&cat.onboarding_definitions(), "claude-code");
    if cfg!(windows) {
        assert!(
            codex
                .install_command
                .as_deref()
                .is_some_and(|c| c.starts_with("npm.cmd ")),
            "expected npm.cmd install command on Windows, got {:?}",
            codex.install_command
        );
        let sign_in = claude.sign_in.as_ref().unwrap().command.as_str();
        assert!(
            sign_in.starts_with("& '") || sign_in.starts_with("claude.exe "),
            "expected resolved/exe PowerShell-safe claude sign-in on Windows, got {sign_in}"
        );
    } else {
        assert_eq!(
            codex.install_command.as_deref(),
            Some("npm install -g @openai/codex")
        );
        assert_eq!(
            claude.sign_in.as_ref().map(|s| s.command.as_str()),
            Some("claude auth login")
        );
    }
}
