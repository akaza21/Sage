use crate::service::registry::BoundBuild;
use crate::service::registry::access::{
    access_modes, bound_access_modes, effective_mode, governs_session_modes, lists_mode,
    starting_access_modes, turn_mode,
};
use sage_acp_core::{Unavailable, admitted_modes, session_mode, turn_among};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
use sage_domain::harness::HarnessCharacterisation;
use serde_json::json;

#[test]
fn codex_releases_at_or_above_floor_offer_workspace_edits_and_older_builds_degrade() {
    let [major, minor, patch] = PINNED_CODEX_VERSION
        .split('.')
        .map(|part| part.parse::<u32>().unwrap())
        .collect::<Vec<_>>()[..]
    else {
        panic!("the pinned version has three components");
    };
    let ids = |version: &str| {
        let characterised = sage_acp_core::codex_characterisation(&format!("codex-cli {version}"))
            .runs_tested_features();
        access_modes("codex-app-server", version, characterised)
            .into_iter()
            .map(|mode| mode.id)
            .collect::<Vec<_>>()
    };
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, ReadOnly, WorkspaceWrite};
    let every = [ReadOnly, WorkspaceWrite, Ask, AcceptEdits, Auto, FullAccess];
    assert_eq!(ids(PINNED_CODEX_VERSION), every);
    assert_eq!(ids(&format!("{major}.{minor}.{}", patch + 1)), every);
    assert_eq!(ids(&format!("{major}.{}.0", minor - 1)), [ReadOnly]);
    assert_eq!(ids("0.166.9"), [ReadOnly]);
    assert_eq!(ids("0.167.0-rc.1"), [ReadOnly]);
    assert_eq!(ids("0.170.0"), every);
    assert_eq!(ids("0.175.0"), every);
    assert_eq!(ids("1.0.0"), [ReadOnly]);
}

#[test]
fn codex_modes_an_administrator_forbids_are_not_listed() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, ReadOnly, WorkspaceWrite};
    let offered = |forbidden: &[SessionAccessMode]| {
        let bound = BoundBuild {
            reported_version: PINNED_CODEX_VERSION.into(),
            characterisation: HarnessCharacterisation::Characterised,
            account_model_discovery: true,
            start_mode: None,
            forbidden_modes: forbidden.to_vec(),
        };
        let modes = bound_access_modes("codex-app-server", &bound);
        assert_eq!(modes.iter().filter(|mode| mode.fallback).count(), 1);
        assert!(modes[0].fallback);
        modes.into_iter().map(|mode| mode.id).collect::<Vec<_>>()
    };
    assert_eq!(
        offered(&[ReadOnly, WorkspaceWrite, Auto, FullAccess]),
        [Ask, AcceptEdits]
    );
    assert_eq!(
        offered(&[ReadOnly, WorkspaceWrite, Ask, AcceptEdits, FullAccess]),
        [ReadOnly, Auto],
        "a chat never moves from Read-only to a mode that does not ask"
    );
}

#[test]
fn uncharacterised_codex_cannot_offer_workspace_write() {
    let modes = access_modes("codex-app-server", PINNED_CODEX_VERSION, false);
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].id, SessionAccessMode::ReadOnly);
}

#[test]
fn a_binding_offering_auto_defaults_to_it_and_every_other_to_its_safest_mode() {
    use SessionAccessMode::{Auto, ReadOnly};
    for (binding, expected) in [
        ("claude-code-sdk", Some(Auto)),
        ("codex-app-server", Some(ReadOnly)),
        ("opencode-acp", Some(ReadOnly)),
        ("pi-rpc", Some(ReadOnly)),
        ("omp-native-acp", None),
    ] {
        assert_eq!(
            effective_mode(binding, PINNED_CODEX_VERSION, None, true),
            expected,
            "{binding}"
        );
    }
}

#[test]
fn unsupported_saved_access_never_escalates() {
    use SessionAccessMode::{Ask, FullAccess, ReadOnly, WorkspaceWrite};
    assert_eq!(
        effective_mode("codex-app-server", PINNED_CODEX_VERSION, Some(Ask), true),
        Some(Ask)
    );
    assert_eq!(
        effective_mode("claude-code-sdk", "2.1.320", Some(ReadOnly), true),
        None
    );
    assert_eq!(
        effective_mode("claude-code-sdk", "2.1.320", Some(FullAccess), true),
        Some(FullAccess)
    );
    assert_eq!(
        effective_mode(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            Some(FullAccess),
            false
        ),
        Some(ReadOnly)
    );
    assert_eq!(
        effective_mode("claude-code-sdk", "2.1.320", Some(Ask), true),
        Some(Ask)
    );
    assert_eq!(
        effective_mode("claude-agent-acp", "2.1.320", Some(Ask), true),
        None
    );
    assert_eq!(
        effective_mode("opencode-acp", "1", Some(WorkspaceWrite), true),
        Some(WorkspaceWrite)
    );
    assert_eq!(
        effective_mode("omp-native-acp", "1", Some(ReadOnly), true),
        None
    );
}

#[test]
fn access_policy_wire_only_admits_enforced_modes() {
    for (binding, version, modes) in [
        (
            "codex-app-server",
            PINNED_CODEX_VERSION,
            vec![
                "readOnly",
                "workspaceWrite",
                "ask",
                "acceptEdits",
                "auto",
                "fullAccess",
            ],
        ),
        (
            "claude-code-sdk",
            "2.1.320",
            vec!["ask", "acceptEdits", "plan", "auto", "fullAccess"],
        ),
        (
            "opencode-acp",
            "1",
            vec!["readOnly", "ask", "workspaceWrite"],
        ),
        ("omp-native-acp", "1", vec![]),
        ("unknown", "1", vec![]),
    ] {
        let wire = serde_json::to_value(access_modes(binding, version, true)).unwrap();
        assert_eq!(
            wire.as_array()
                .unwrap()
                .iter()
                .map(|mode| mode["id"].clone())
                .collect::<Vec<_>>(),
            modes.iter().map(|mode| json!(mode)).collect::<Vec<_>>(),
            "{binding}"
        );
        for mode in wire.as_array().unwrap() {
            assert!(!mode["label"].as_str().unwrap().is_empty());
            assert!(!mode["description"].as_str().unwrap().is_empty());
            assert_ne!(mode["label"], "Approve for me");
            let default = if binding == "claude-code-sdk" {
                "auto"
            } else {
                modes[0]
            };
            assert_eq!(mode["fallback"], mode["id"] == default, "{binding}");
        }
    }
    let codex =
        serde_json::to_value(access_modes("codex-app-server", PINNED_CODEX_VERSION, true)).unwrap();
    assert_eq!(
        codex[1]["description"],
        "Edits and commands run without asking inside the workspace and temp folders; no network access."
    );
}

#[test]
fn claude_sdk_access_modes_select_its_advertised_permission_modes() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite};
    let wire = serde_json::to_value(access_modes("claude-code-sdk", "2.1.320", true)).unwrap();
    assert_eq!(
        wire.as_array()
            .unwrap()
            .iter()
            .map(|mode| (mode["id"].clone(), mode["sessionModeId"].clone()))
            .collect::<Vec<_>>(),
        vec![
            (json!("ask"), json!("default")),
            (json!("acceptEdits"), json!("acceptEdits")),
            (json!("plan"), json!("plan")),
            (json!("auto"), json!("auto")),
            (json!("fullAccess"), json!("bypassPermissions")),
        ]
    );
    for (mode, native) in [
        (Ask, Some("default")),
        (AcceptEdits, Some("acceptEdits")),
        (Plan, Some("plan")),
        (Auto, Some("auto")),
        (FullAccess, Some("bypassPermissions")),
        (ReadOnly, None),
        (WorkspaceWrite, None),
    ] {
        assert_eq!(session_mode("claude-code-sdk", mode), native, "{mode:?}");
    }
    assert_eq!(
        effective_mode(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            Some(FullAccess),
            true
        ),
        Some(FullAccess)
    );
    for binding in ["opencode-acp", "pi-rpc"] {
        assert_eq!(session_mode(binding, FullAccess), None);
        assert!(
            access_modes(binding, PINNED_CODEX_VERSION, true)
                .iter()
                .all(
                    |mode| !matches!(mode.id, AcceptEdits | Plan | Auto | FullAccess)
                        && mode.session_mode_id.is_none()
                )
        );
        assert_eq!(
            effective_mode(binding, PINNED_CODEX_VERSION, Some(FullAccess), true),
            Some(ReadOnly)
        );
    }
    assert_eq!(
        effective_mode("claude-code-sdk", "2.1.320", Some(FullAccess), true),
        Some(FullAccess)
    );
    assert_eq!(
        effective_mode(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            Some(FullAccess),
            false
        ),
        Some(ReadOnly)
    );
    assert_eq!(
        effective_mode("claude-code-sdk", "2.1.320", None, true),
        Some(Auto)
    );
}

#[test]
fn the_claude_sdk_binding_governs_its_modes_through_the_access_path() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly};
    let registry = crate::service::registry::BindingRegistry::default();
    for binding in [
        "claude-code-sdk",
        sage_binding_claude::LEGACY_CLAUDE_BINDING_ID,
    ] {
        assert_eq!(governs_session_modes(&registry, binding), Some(true));
    }
    let wire = serde_json::to_value(access_modes("claude-code-sdk", "2.1.320", true)).unwrap();
    assert_eq!(
        wire.as_array()
            .unwrap()
            .iter()
            .map(|mode| (mode["id"].clone(), mode["sessionModeId"].clone()))
            .collect::<Vec<_>>(),
        vec![
            (json!("ask"), json!("default")),
            (json!("acceptEdits"), json!("acceptEdits")),
            (json!("plan"), json!("plan")),
            (json!("auto"), json!("auto")),
            (json!("fullAccess"), json!("bypassPermissions")),
        ]
    );
    assert!(!Auto.needs_confirmation() && Auto.is_default_eligible());
    assert!(FullAccess.needs_confirmation() && !FullAccess.is_default_eligible());
    assert!(lists_mode(&registry, "claude-code-sdk", AcceptEdits));
    assert!(lists_mode(&registry, "claude-code-sdk", Plan));
    assert!(lists_mode(&registry, "claude-code-sdk", Ask));
    assert!(lists_mode(&registry, "claude-code-sdk", Auto));
    assert!(lists_mode(&registry, "claude-code-sdk", FullAccess));
    assert!(!lists_mode(&registry, "claude-code-sdk", ReadOnly));
    assert_eq!(
        session_mode("claude-code-sdk", FullAccess),
        Some("bypassPermissions")
    );
    assert_eq!(
        effective_mode("claude-code-sdk", "2.1.320", Some(FullAccess), true),
        Some(FullAccess)
    );
}

#[test]
fn a_chat_choice_applies_only_where_the_binding_carries_it() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite};
    let claude = |chat, default| turn_mode("claude-code-sdk", "2.1.320", true, chat, default);
    assert_eq!(claude(Some(FullAccess), None), Some(FullAccess));
    assert_eq!(claude(Some(FullAccess), Some(Plan)), Some(FullAccess));
    assert_eq!(claude(Some(Auto), Some(AcceptEdits)), Some(Auto));
    assert_eq!(claude(Some(Plan), Some(AcceptEdits)), Some(Plan));
    assert_eq!(claude(None, None), Some(Auto));
    assert_eq!(claude(None, Some(AcceptEdits)), Some(AcceptEdits));
    assert_eq!(claude(None, Some(ReadOnly)), None);
    assert_eq!(claude(Some(WorkspaceWrite), Some(Plan)), Some(Plan));
    assert_eq!(
        turn_mode(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            true,
            Some(FullAccess),
            Some(WorkspaceWrite)
        ),
        Some(FullAccess)
    );
    assert_eq!(
        turn_mode("opencode-acp", "1", true, Some(FullAccess), None),
        Some(ReadOnly)
    );
    assert_eq!(
        turn_mode("opencode-acp", "1", true, Some(Ask), Some(ReadOnly)),
        Some(Ask)
    );
}

#[test]
fn the_harness_settings_start_mode_is_the_default_where_the_binding_lists_it() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, Plan, ReadOnly, WorkspaceWrite};
    let default = |binding, version, start| {
        let modes = starting_access_modes(binding, version, true, start);
        let defaults: Vec<_> = modes.iter().filter(|mode| mode.fallback).collect();
        assert!(defaults.len() <= 1, "{binding}");
        defaults.first().map(|mode| mode.id)
    };
    let claude = |start| default("claude-code-sdk", "2.1.320", start);
    assert_eq!(claude(None), Some(Auto));
    assert_eq!(claude(Some("plan")), Some(Plan));
    assert_eq!(claude(Some("default")), Some(Ask));
    assert_eq!(claude(Some("bypassPermissions")), Some(Auto));
    assert_eq!(claude(Some("dontAsk")), Some(Auto));
    for start in [None, Some("plan"), Some("auto")] {
        assert_eq!(
            default("codex-app-server", PINNED_CODEX_VERSION, start),
            Some(ReadOnly)
        );
        assert_eq!(default("pi-rpc", "1", start), Some(ReadOnly));
        assert_eq!(default("opencode-acp", "1", start), Some(ReadOnly));
    }
    let admitted = starting_access_modes("claude-code-sdk", "2.1.320", true, Some("plan"));
    assert_eq!(turn_among(&admitted, None, None), Some(Plan));
    assert_eq!(
        turn_among(&admitted, None, Some(AcceptEdits)),
        Some(AcceptEdits)
    );
    assert_eq!(
        turn_among(&admitted, Some(Auto), Some(AcceptEdits)),
        Some(Auto)
    );
    assert_eq!(turn_among(&admitted, None, Some(WorkspaceWrite)), None);
    assert_eq!(turn_among(&admitted, Some(Ask), None), Some(Ask));
}

#[test]
fn pi_offers_more_than_read_only_only_with_its_bridge_and_says_why_not() {
    use SessionAccessMode::{AcceptEdits, Ask, FullAccess, ReadOnly, WorkspaceWrite};
    let modes = |bridge| {
        admitted_modes("pi-rpc", true, bridge)
            .into_iter()
            .map(|mode| (mode.id, mode.description))
            .collect::<Vec<_>>()
    };
    let available = modes(Ok(()));
    assert_eq!(
        available.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![ReadOnly, WorkspaceWrite, Ask, AcceptEdits, FullAccess]
    );
    for missing in [Unavailable::Missing, Unavailable::Modified] {
        assert_eq!(
            modes(Err(missing)),
            vec![(
                ReadOnly,
                "Workspace edits are unavailable: this Sage build's Pi bridge is missing or altered."
                    .to_owned()
            )]
        );
    }
    assert_eq!(
        modes(Err(Unavailable::UnsupportedVersion)),
        vec![(
            ReadOnly,
            "Read-only tools only; workspace editing is not admitted.".to_owned()
        )]
    );
    assert_eq!(
        admitted_modes("pi-rpc", false, Ok(()))
            .into_iter()
            .map(|mode| mode.id)
            .collect::<Vec<_>>(),
        vec![ReadOnly]
    );
}

#[test]
fn antigravity_access_modes_admit_full_access_and_keep_auto_default() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite};
    let registry = crate::service::registry::BindingRegistry::default();
    assert_eq!(
        governs_session_modes(&registry, "antigravity-acp"),
        Some(true)
    );
    let wire = serde_json::to_value(access_modes("antigravity-acp", "1.5.30", true)).unwrap();
    assert_eq!(
        wire.as_array()
            .unwrap()
            .iter()
            .map(|mode| (
                mode["id"].clone(),
                mode["sessionModeId"].clone(),
                mode["fallback"].clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (json!("ask"), json!("default"), json!(false)),
            (json!("acceptEdits"), json!("accept-edits"), json!(false)),
            (json!("plan"), json!("plan"), json!(false)),
            (json!("auto"), json!("auto"), json!(true)),
            (json!("fullAccess"), json!("auto"), json!(false)),
        ]
    );
    let auto_desc = wire[3]["description"].as_str().unwrap();
    assert!(
        !auto_desc.contains("OS sandbox"),
        "Auto description must not claim an OS sandbox when Sage does not pass --sandbox: {auto_desc}"
    );
    assert_eq!(wire[4]["label"], "Full access");
    for (mode, native) in [
        (Ask, Some("default")),
        (AcceptEdits, Some("accept-edits")),
        (Plan, Some("plan")),
        (Auto, Some("auto")),
        (FullAccess, Some("auto")),
        (ReadOnly, None),
        (WorkspaceWrite, None),
    ] {
        assert_eq!(session_mode("antigravity-acp", mode), native, "{mode:?}");
    }
    assert!(lists_mode(&registry, "antigravity-acp", Ask));
    assert!(lists_mode(&registry, "antigravity-acp", AcceptEdits));
    assert!(lists_mode(&registry, "antigravity-acp", Plan));
    assert!(lists_mode(&registry, "antigravity-acp", Auto));
    assert!(lists_mode(&registry, "antigravity-acp", FullAccess));
    assert!(!lists_mode(&registry, "antigravity-acp", ReadOnly));
    assert_eq!(
        effective_mode("antigravity-acp", "1.5.30", None, true),
        Some(Auto)
    );
    assert_eq!(
        effective_mode("antigravity-acp", "1.5.30", Some(FullAccess), true),
        Some(FullAccess)
    );
    assert_eq!(
        turn_mode(
            "antigravity-acp",
            "1.5.30",
            true,
            Some(FullAccess),
            Some(Auto)
        ),
        Some(FullAccess)
    );
    let started = starting_access_modes("antigravity-acp", "1.5.30", true, Some("auto"));
    let defaults: Vec<_> = started.iter().filter(|mode| mode.fallback).collect();
    assert_eq!(defaults.len(), 1);
    assert_eq!(defaults[0].id, Auto);
}

#[test]
fn antigravity_service_launch_flag_and_mode_switch_recycle_boundary() {
    use crate::service::registry::{BindingProjectRoot, BindingRegistry, StandardAcpProjectRoots};
    use crate::test_support::{ChatCreateStore, ProjectCreateStore, WorkbenchStore, block_on};
    use sage_acp_protocol::{
        contract::{
            ClientIntentId, ProjectGeneration, RuntimeEpoch, SageChatId, SageProjectId, SageRootId,
            SageTurnId,
        },
        intent::BindingId,
        scheduler::RuntimeOwner,
    };
    use sage_acp_runtime::{
        HostCancelIntent, HostCloseIntent, HostError, HostPromptIntent, NativeRpcCompletionSink,
        PromptWrite, RuntimeEngine, RuntimeHost,
    };
    use sage_acp_store::{
        ActivateSessionCommand, AdapterTurnCursor, PrepareTurnCommand, StartSessionCommand,
    };
    use sage_binding_acp::{ANTIGRAVITY_BINDING_ID, AntigravityBindingRegistration};
    use sage_project::ProjectRootAuthority;
    use sage_workbench_store::ProjectRegistryStore;
    use std::{sync::Arc, time::Instant};

    struct StubIdleEngine {
        tree: std::sync::Mutex<Option<sage_acp_protocol::scheduler::TreeLease>>,
    }
    impl RuntimeEngine for StubIdleEngine {
        fn activate(&mut self, _: &RuntimeOwner) -> Result<(), HostError> {
            Ok(())
        }
        fn begin_native_rpc(
            &mut self,
            _: &sage_acp_core::NativeRpcIntent,
            _: Instant,
            completion: NativeRpcCompletionSink,
        ) -> Result<(), HostError> {
            completion.complete(Err(HostError::State));
            Ok(())
        }
        fn prepare_prompt(&mut self, _: &HostPromptIntent) -> Result<SageTurnId, HostError> {
            Err(HostError::State)
        }
        fn dispatch_prompt(
            &mut self,
            _: &RuntimeOwner,
            _: &SageTurnId,
        ) -> Result<PromptWrite, HostError> {
            Err(HostError::State)
        }
        fn retry_prompt(
            &mut self,
            _: &RuntimeOwner,
            _: &SageTurnId,
        ) -> Result<PromptWrite, HostError> {
            Err(HostError::State)
        }
        fn record_delivery_unknown(
            &mut self,
            _: &RuntimeOwner,
            _: &SageTurnId,
        ) -> Result<(), HostError> {
            Err(HostError::State)
        }
        fn record_retry_exhausted(
            &mut self,
            _: &RuntimeOwner,
            _: &SageTurnId,
        ) -> Result<(), HostError> {
            Err(HostError::State)
        }
        fn begin_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
            Err(HostError::State)
        }
        fn dispatch_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
            Err(HostError::State)
        }
        fn accept_terminal(&mut self, _: &AdapterTurnCursor) -> Result<(), HostError> {
            Ok(())
        }
        fn begin_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
            Ok(())
        }
        fn converge_zero(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
            Ok(())
        }
        fn finalize_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
            Ok(())
        }
        fn shutdown(&mut self, _: Instant) -> Result<(), HostError> {
            if let Some(tree) = self.tree.lock().unwrap().take() {
                let _ = tree.zero_process_converged();
            }
            Ok(())
        }
    }

    struct StubShutdown;
    impl sage_acp_runtime::RuntimeShutdownRecovery for StubShutdown {
        fn shutdown_recovery_before(
            &self,
            _: Instant,
        ) -> Result<sage_acp_core::ZeroProcessToken, HostError> {
            Ok(sage_acp_core::ZeroProcessToken::for_test(1))
        }
    }

    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-svc-agy-access");
    let root_path = temp.path().join("workspace");
    std::fs::create_dir_all(&root_path).unwrap();
    let root_path = root_path.canonicalize().unwrap();
    let exe = root_path.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    std::fs::write(&exe, b"synthetic-agy-svc").unwrap();

    let database =
        crate::test_support::open_database(std::path::Path::new(":memory:")).expect("db");
    let project = database.create_project_with_chat(&root_path).unwrap();
    let project_id = SageProjectId::parse(project.id.clone()).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let chat_id = SageChatId::parse(
        database
            .create_chat(&sage_domain::chat::ProjectLayoutRequest {
                project_id: project.id.clone(),
                tabs: snapshot.tabs,
                active_tab_id: snapshot.active_tab_id,
                selected_root_id: snapshot.selected_root_id,
                selected_resource: snapshot.selected_resource,
            })
            .unwrap(),
    )
    .unwrap();
    let root_rec = database
        .root_records(project_id.as_str())
        .unwrap()
        .pop()
        .unwrap();
    let root_id = SageRootId::parse(root_rec.id).unwrap();

    let agy_reg = AntigravityBindingRegistration::admitted_for_test(&exe, "1.5.30");
    let registry = Arc::new(BindingRegistry::new_with_antigravity_for_test(
        sage_binding_codex::startup_codex_binding_registration(),
        agy_reg,
    ));
    let service = crate::service::AcpService::new_with_registry_for_test(
        database.clone(),
        Arc::clone(&registry),
    )
    .expect("service");
    let binding_id = BindingId::new("bindingId", ANTIGRAVITY_BINDING_ID).unwrap();

    let make_root = || {
        BindingProjectRoot::StandardAcp(StandardAcpProjectRoots {
            primary: ProjectRootAuthority::for_test(
                project_id.clone(),
                ProjectGeneration::new(1).unwrap(),
                root_id.clone(),
                &root_path,
            )
            .unwrap(),
            additional: Vec::new(),
        })
    };

    let page = service
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .unwrap();
    let started = block_on(service.start_session(
        service.resolve_session_binding(&binding_id).unwrap(),
        &make_root(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: binding_id.clone(),
            binding_digest: String::new(),
            harness_version: None,
            model_id: None,
            now_millis: sage_core::time::now_millis(),
        },
    ))
    .expect("start session");

    let prepare_args = |mode: SessionAccessMode| -> (bool, Vec<String>) {
        service.set_harness_turn_access(Arc::new(move |_| {
            Some((mode, session_mode(ANTIGRAVITY_BINDING_ID, mode), false))
        }));
        let admitted = service.resolve_session_binding(&binding_id).unwrap();
        let digest = admitted.identity().artifact_digest.to_owned();
        let mut probe = service
            .prepare_session_activation_for_test(
                admitted,
                ActivateSessionCommand {
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    expected_projection_revision: started.projection_revision,
                    client_intent_id: ClientIntentId::new(),
                    session_id: started.session_id.clone(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    artifact_digest: digest,
                    now_millis: sage_core::time::now_millis(),
                },
                make_root(),
            )
            .expect("prepare activation");
        let args = probe
            .launch_spec()
            .expect("launch spec")
            .fixed_args
            .as_slice()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        (probe.launched_full_access(), args)
    };

    let (auto_flag, auto_args) = prepare_args(SessionAccessMode::Auto);
    assert!(!auto_flag);
    assert_eq!(auto_args, vec!["acp"]);

    let (full_flag, full_args) = prepare_args(SessionAccessMode::FullAccess);
    assert!(full_flag);
    assert_eq!(full_args, vec!["acp", "--dangerously-skip-permissions"]);

    // Same-flag mode on a live lane does not recycle (preserves exact runtime_epoch).
    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let tree = service.reserve_tree_for_test(owner.clone());
    let turn_guard = tree.reserve_turn().expect("reserve turn");
    let host = Arc::new(
        RuntimeHost::start_with_shutdown_recovery(
            StubIdleEngine {
                tree: std::sync::Mutex::new(Some(tree)),
            },
            Arc::new(StubShutdown),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    let prompt_intent = |mode: SessionAccessMode| HostPromptIntent {
        command: PrepareTurnCommand {
            project_id: project_id.clone(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: chat_id.clone(),
            session_id: started.session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            prompt: sage_acp_core::Prompt::new("prompt", "hello").unwrap(),
            now_millis: sage_core::time::now_millis(),
        },
        access_mode: mode,
    };
    let unchanged = service
        .recycle_for_access_mode_if_needed(&binding_id, prompt_intent(SessionAccessMode::Auto))
        .expect("matching non-full-access mode keeps existing runtime");
    assert_eq!(
        unchanged.command.runtime_epoch,
        RuntimeEpoch::new(1).unwrap()
    );
    assert!(service.holds_lane_for_test(&owner));

    // Switching to FullAccess while a turn is running refuses cleanly without killing the turn.
    let refused = service
        .recycle_for_access_mode_if_needed(
            &binding_id,
            prompt_intent(SessionAccessMode::FullAccess),
        )
        .err()
        .expect("running turn blocks access-mode process recycle");
    assert!(matches!(
        refused.error,
        crate::service::SessionDispatchError::Operation(
            crate::service::CodexSessionError::PromptRefused(_)
        )
    ));
    assert!(service.holds_lane_for_test(&owner));

    // Once the running turn clears, switching Auto -> FullAccess releases the old runtime cleanly.
    turn_guard.abort_before_durable_commit().unwrap();
    let _ = service.recycle_for_access_mode_if_needed(
        &binding_id,
        prompt_intent(SessionAccessMode::FullAccess),
    );
    assert!(
        !service.holds_lane_for_test(&owner),
        "mismatching FullAccess switch must release the previous runtime lane before relaunch"
    );
}

#[test]
fn cold_full_access_override_and_live_antigravity_transitions() {
    use crate::service::registry::{BindingProjectRoot, BindingRegistry, StandardAcpProjectRoots};
    use crate::service::{CodexSessionError, SessionDispatchError};
    use crate::test_support::{ChatCreateStore, ProjectCreateStore, WorkbenchStore, block_on};
    use sage_acp_protocol::{
        contract::{
            ClientIntentId, ProjectGeneration, RuntimeEpoch, SageChatId, SageProjectId, SageRootId,
        },
        intent::BindingId,
    };
    use sage_acp_store::{ActivateSessionCommand, CloseSessionCommand, StartSessionCommand};
    use sage_binding_acp::{ANTIGRAVITY_BINDING_ID, AntigravityBindingRegistration};
    use sage_project::ProjectRootAuthority;
    use sage_workbench_store::ProjectRegistryStore;
    use std::sync::Arc;

    // 1. Human-readable dispatch errors never leak raw Rust Debug representations.
    let recovery_msg = SessionDispatchError::Operation(CodexSessionError::Recovery).user_message();
    assert!(!recovery_msg.contains("Operation(") && !recovery_msg.contains("Recovery"));
    assert!(
        SessionDispatchError::Operation(CodexSessionError::DeliveryUnknown)
            .user_message()
            .contains("may have already been delivered")
    );
    assert_eq!(
        SessionDispatchError::Operation(CodexSessionError::PromptRefused("custom refusal"))
            .user_message(),
        "custom refusal"
    );

    // 2. Explicit full_access_override launches --dangerously-skip-permissions on cold start
    //    even when set_harness_turn_access is unset (matching apps/sage-gpui).
    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-svc-agy-cold-fullaccess");
    let root_path = temp.path().join("workspace");
    std::fs::create_dir_all(&root_path).unwrap();
    let root_path = root_path.canonicalize().unwrap();
    let exe = root_path.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    std::fs::write(&exe, b"synthetic-agy-cold").unwrap();
    let db = crate::test_support::open_database(std::path::Path::new(":memory:")).expect("db");
    let project = db.create_project_with_chat(&root_path).unwrap();
    let pid = SageProjectId::parse(project.id.clone()).unwrap();
    let snap = db.bootstrap_snapshot().unwrap();
    let cid = SageChatId::parse(
        db.create_chat(&sage_domain::chat::ProjectLayoutRequest {
            project_id: project.id,
            tabs: snap.tabs,
            active_tab_id: snap.active_tab_id,
            selected_root_id: snap.selected_root_id,
            selected_resource: snap.selected_resource,
        })
        .unwrap(),
    )
    .unwrap();
    let rid = SageRootId::parse(db.root_records(pid.as_str()).unwrap().pop().unwrap().id).unwrap();
    let registry = Arc::new(BindingRegistry::new_with_antigravity_for_test(
        sage_binding_codex::startup_codex_binding_registration(),
        AntigravityBindingRegistration::admitted_for_test(&exe, "1.5.30"),
    ));
    let svc = crate::service::AcpService::new_with_registry_for_test(db, registry).unwrap();
    let bid = BindingId::new("bindingId", ANTIGRAVITY_BINDING_ID).unwrap();
    let make_root = || {
        BindingProjectRoot::StandardAcp(StandardAcpProjectRoots {
            primary: ProjectRootAuthority::for_test(
                pid.clone(),
                ProjectGeneration::new(1).unwrap(),
                rid.clone(),
                &root_path,
            )
            .unwrap(),
            additional: Vec::new(),
        })
    };
    let rev = svc
        .load_chat_page(pid.clone(), cid.clone(), None)
        .unwrap()
        .projection_revision;
    let started = block_on(svc.start_session(
        svc.resolve_session_binding(&bid).unwrap(),
        &make_root(),
        StartSessionCommand {
            project_id: pid.clone(),
            chat_id: cid.clone(),
            expected_projection_revision: rev,
            client_intent_id: ClientIntentId::new(),
            binding_id: bid.clone(),
            binding_digest: String::new(),
            harness_version: None,
            model_id: None,
            now_millis: sage_core::time::now_millis(),
        },
    ))
    .unwrap();
    for (override_flag, expected_flag, expected_args) in [
        (Some(false), false, vec!["acp"]),
        (
            Some(true),
            true,
            vec!["acp", "--dangerously-skip-permissions"],
        ),
    ] {
        let admitted = svc.resolve_session_binding(&bid).unwrap();
        let digest = admitted.identity().artifact_digest.to_owned();
        let (launched, args) = svc
            .prepare_session_activation_override_args_for_test(
                admitted,
                ActivateSessionCommand {
                    project_id: pid.clone(),
                    chat_id: cid.clone(),
                    expected_projection_revision: started.projection_revision,
                    client_intent_id: ClientIntentId::new(),
                    session_id: started.session_id.clone(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    artifact_digest: digest,
                    now_millis: sage_core::time::now_millis(),
                },
                make_root(),
                override_flag,
            )
            .unwrap();
        assert_eq!(launched, expected_flag);
        assert_eq!(args, expected_args);
    }

    // 3. Live end-to-end check against real agy.exe (when installed):
    //    projectless cold FullAccess (no recycle) + projectless & scoped 0-turn Auto <-> FullAccess.
    let agy_exe = std::path::PathBuf::from(r"C:\Users\Pragyash\AppData\Local\agy\bin\agy.exe");
    if !agy_exe.is_file() {
        return;
    }
    struct DbRoots(SageProjectId, ProjectGeneration);
    impl crate::service::project_roots::ProjectRoots for DbRoots {
        fn project_id(&self) -> &SageProjectId {
            &self.0
        }
        fn root_authority(
            &self,
            database: &sage_db::database::Database,
            root_id: &SageRootId,
        ) -> Result<ProjectRootAuthority, sage_project::ProjectRootAcquisitionError> {
            database.project_root_authority_for(&self.0, self.1, root_id)
        }
    }
    struct NoopSink;
    impl sage_acp_runtime::NotificationSink for NoopSink {
        fn publish(
            &self,
            _: sage_acp_core::ProjectionChangedV1,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), sage_acp_runtime::NotificationError>>
                    + Send
                    + '_,
            >,
        > {
            Box::pin(async { Ok(()) })
        }
    }
    let live_db = crate::test_support::open_database(&temp.path().join("sage.db")).unwrap();
    let live_reg = Arc::new(BindingRegistry::new_with_antigravity_for_test(
        sage_binding_codex::startup_codex_binding_registration(),
        AntigravityBindingRegistration::admitted_for_test(&agy_exe, "1.5.30"),
    ));
    let live = crate::service::AcpService::new_with_notification_sink_and_registry(
        live_db.clone(),
        Arc::new(NoopSink),
        live_reg,
        crate::service::ServiceHostConfig::default(),
    )
    .unwrap();
    let gen1 = ProjectGeneration::new(1).unwrap();
    let start_and_activate = |p: &SageProjectId, c: &SageChatId, full: bool| {
        live.project_switched(p).unwrap();
        live.acknowledge_projection_bootstrap();
        let roots = DbRoots(p.clone(), gen1);
        let admitted = live.resolve_session_binding(&bid).unwrap();
        let root = admitted.project_root(&live_db, &roots).unwrap();
        let rev = live
            .load_chat_page(p.clone(), c.clone(), None)
            .unwrap()
            .projection_revision;
        let started = block_on(live.start_session(
            admitted,
            &root,
            StartSessionCommand {
                project_id: p.clone(),
                chat_id: c.clone(),
                expected_projection_revision: rev,
                client_intent_id: ClientIntentId::new(),
                binding_id: bid.clone(),
                binding_digest: String::new(),
                harness_version: None,
                model_id: None,
                now_millis: sage_core::time::now_millis(),
            },
        ))
        .unwrap();
        let admitted_act = live.resolve_session_binding(&bid).unwrap();
        let digest = admitted_act.identity().artifact_digest.to_owned();
        block_on(live.activate_session_with_full_access(
            admitted_act,
            ActivateSessionCommand {
                project_id: p.clone(),
                chat_id: c.clone(),
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
                session_id: started.session_id,
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                artifact_digest: digest,
                now_millis: sage_core::time::now_millis(),
            },
            root,
            Some(full),
        ))
        .unwrap()
    };
    let close_live = |owner: sage_acp_protocol::scheduler::RuntimeOwner| {
        let rev = live
            .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
            .unwrap()
            .projection_revision;
        live.close_session(CloseSessionCommand {
            project_id: owner.project_id,
            chat_id: owner.chat_id,
            expected_projection_revision: rev,
            client_intent_id: ClientIntentId::new(),
            session_id: owner.session_id,
            runtime_epoch: owner.runtime_epoch,
            now_millis: sage_core::time::now_millis(),
        })
        .unwrap();
    };

    // Projectless chat: cold FullAccess (zero recycle), then 0-turn FullAccess -> Auto -> FullAccess.
    let priv_cid_str = uuid::Uuid::new_v4().to_string();
    sage_workbench_store::create_private_chat(&live_db, &priv_cid_str).unwrap();
    let priv_pid = SageProjectId::parse(live_db.active_project_id().unwrap().unwrap()).unwrap();
    let priv_cid = SageChatId::parse(priv_cid_str).unwrap();
    let priv_owner = start_and_activate(&priv_pid, &priv_cid, true);
    let unchanged = block_on(live.ensure_access_mode_runtime(
        &bid,
        priv_owner.clone(),
        gen1,
        SessionAccessMode::FullAccess,
        None,
    ))
    .unwrap();
    assert_eq!(unchanged, priv_owner);
    let to_auto = block_on(live.ensure_access_mode_runtime(
        &bid,
        priv_owner.clone(),
        gen1,
        SessionAccessMode::Auto,
        None,
    ))
    .unwrap();
    assert_ne!(to_auto.session_id, priv_owner.session_id);
    let back_full = block_on(live.ensure_access_mode_runtime(
        &bid,
        to_auto.clone(),
        gen1,
        SessionAccessMode::FullAccess,
        None,
    ))
    .unwrap();
    assert_ne!(back_full.session_id, to_auto.session_id);
    close_live(back_full);

    // Project-scoped chat: 0-turn Auto -> FullAccess transition succeeds without Operation(Recovery).
    let scoped_ws = temp.path().join("project-ws");
    std::fs::create_dir_all(&scoped_ws).unwrap();
    let scoped_ws = scoped_ws.canonicalize().unwrap();
    let scoped_proj = live_db.create_project_with_chat(&scoped_ws).unwrap();
    let scoped_pid = SageProjectId::parse(scoped_proj.id.clone()).unwrap();
    let scoped_snap = live_db.bootstrap_snapshot().unwrap();
    let scoped_cid = SageChatId::parse(
        live_db
            .create_chat(&sage_domain::chat::ProjectLayoutRequest {
                project_id: scoped_proj.id,
                tabs: scoped_snap.tabs,
                active_tab_id: scoped_snap.active_tab_id,
                selected_root_id: scoped_snap.selected_root_id,
                selected_resource: scoped_snap.selected_resource,
            })
            .unwrap(),
    )
    .unwrap();
    let scoped_auto = start_and_activate(&scoped_pid, &scoped_cid, false);
    let scoped_full = block_on(live.ensure_access_mode_runtime(
        &bid,
        scoped_auto.clone(),
        gen1,
        SessionAccessMode::FullAccess,
        None,
    ))
    .unwrap();
    assert_ne!(scoped_full.session_id, scoped_auto.session_id);
    close_live(scoped_full);
}
