use crate::service::registry::BoundBuild;
use crate::service::registry::access::{
    access_modes, bound_access_modes, effective_mode, governs_session_modes, lists_mode,
    starting_access_modes, turn_mode,
};
use sage_acp_core::{Unavailable, admitted_modes, resolve_turn_among, session_mode};
use sage_acp_protocol::access_mode::{
    AccessModeCapability,
    SessionAccessMode::{self, AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite},
};
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
use sage_domain::harness::HarnessCharacterisation;

const EVERY_CODEX_MODE: [SessionAccessMode; 6] =
    [ReadOnly, WorkspaceWrite, Ask, AcceptEdits, Auto, FullAccess];

fn ids(modes: Vec<AccessModeCapability>) -> Vec<SessionAccessMode> {
    modes.into_iter().map(|mode| mode.id).collect()
}

#[test]
fn codex_releases_at_or_above_floor_offer_workspace_edits_and_older_builds_degrade() {
    for (version, offered) in [
        (PINNED_CODEX_VERSION, &EVERY_CODEX_MODE[..]),
        ("0.166.9", &[ReadOnly]),
        ("0.167.0-rc.1", &[ReadOnly]),
        ("0.175.0", &EVERY_CODEX_MODE),
        ("1.0.0", &[ReadOnly]),
    ] {
        let characterised = sage_acp_core::codex_characterisation(&format!("codex-cli {version}"))
            .runs_tested_features();
        assert_eq!(
            ids(access_modes("codex-app-server", version, characterised)),
            offered,
            "{version}"
        );
    }
    assert_eq!(
        ids(access_modes(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            false
        )),
        [ReadOnly]
    );
}

#[test]
fn codex_modes_an_administrator_forbids_are_not_listed() {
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
        ids(modes)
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
fn unsupported_saved_access_never_escalates() {
    for (binding, saved, expected) in [
        ("codex-app-server", None, Some(ReadOnly)),
        ("codex-app-server", Some(Ask), Some(Ask)),
        ("codex-app-server", Some(FullAccess), Some(FullAccess)),
        ("claude-code-sdk", None, Some(Auto)),
        ("claude-code-sdk", Some(ReadOnly), None),
        ("claude-code-sdk", Some(FullAccess), Some(FullAccess)),
        ("claude-agent-acp", Some(Ask), None),
        ("antigravity-acp", None, Some(Auto)),
        ("antigravity-acp", Some(FullAccess), Some(FullAccess)),
        ("opencode-acp", None, Some(ReadOnly)),
        ("opencode-acp", Some(WorkspaceWrite), Some(WorkspaceWrite)),
        ("opencode-acp", Some(FullAccess), Some(ReadOnly)),
        ("pi-rpc", None, Some(ReadOnly)),
        ("pi-rpc", Some(FullAccess), Some(ReadOnly)),
        ("omp-native-acp", None, None),
        ("omp-native-acp", Some(ReadOnly), None),
    ] {
        assert_eq!(
            effective_mode(binding, PINNED_CODEX_VERSION, saved, true),
            expected,
            "{binding} saved={saved:?}"
        );
    }
    assert_eq!(
        effective_mode(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            Some(FullAccess),
            false
        ),
        Some(ReadOnly)
    );
}

#[test]
fn bindings_list_only_enforced_modes_with_their_native_session_mode() {
    let registry = crate::service::registry::BindingRegistry::default();
    let unnamed = |modes: &[SessionAccessMode]| modes.iter().map(|mode| (*mode, None)).collect();
    let claude = vec![
        (Ask, Some("default")),
        (AcceptEdits, Some("acceptEdits")),
        (Plan, Some("plan")),
        (Auto, Some("auto")),
        (FullAccess, Some("bypassPermissions")),
    ];
    let antigravity = vec![
        (Ask, Some("default")),
        (AcceptEdits, Some("accept-edits")),
        (Plan, Some("plan")),
        (Auto, Some("auto")),
        (FullAccess, Some("auto")),
    ];
    for (binding, modes, default) in [
        (
            "codex-app-server",
            unnamed(&EVERY_CODEX_MODE),
            Some(ReadOnly),
        ),
        ("claude-code-sdk", claude, Some(Auto)),
        ("antigravity-acp", antigravity, Some(Auto)),
        (
            "opencode-acp",
            unnamed(&[ReadOnly, Ask, WorkspaceWrite]),
            Some(ReadOnly),
        ),
        ("omp-native-acp", Vec::new(), None),
        ("unknown", Vec::new(), None),
    ] {
        let listed = access_modes(binding, PINNED_CODEX_VERSION, true);
        assert_eq!(
            listed
                .iter()
                .map(|mode| (mode.id, mode.session_mode_id.as_deref()))
                .collect::<Vec<_>>(),
            modes,
            "{binding}"
        );
        assert_eq!(
            listed
                .iter()
                .filter(|mode| mode.fallback)
                .map(|mode| mode.id)
                .collect::<Vec<_>>(),
            Vec::from_iter(default),
            "{binding}"
        );
        for mode in [
            ReadOnly,
            WorkspaceWrite,
            Ask,
            AcceptEdits,
            Plan,
            Auto,
            FullAccess,
        ] {
            let native = modes.iter().find(|(id, _)| *id == mode);
            assert_eq!(
                session_mode(binding, mode),
                native.and_then(|(_, native)| *native),
                "{binding} {mode:?}"
            );
            if matches!(binding, "claude-code-sdk" | "antigravity-acp") {
                assert_eq!(
                    lists_mode(&registry, binding, mode),
                    native.is_some(),
                    "{binding} {mode:?}"
                );
            }
        }
    }
    for binding in [
        "claude-code-sdk",
        "antigravity-acp",
        sage_binding_claude::LEGACY_CLAUDE_BINDING_ID,
    ] {
        assert_eq!(governs_session_modes(&registry, binding), Some(true));
    }
    assert!(!Auto.needs_confirmation() && Auto.is_default_eligible());
    assert!(FullAccess.needs_confirmation() && !FullAccess.is_default_eligible());
}

#[test]
fn a_chat_choice_applies_only_where_the_binding_carries_it() {
    for (binding, chat, default, expected) in [
        (
            "claude-code-sdk",
            Some(FullAccess),
            Some(Plan),
            Some(FullAccess),
        ),
        (
            "claude-code-sdk",
            None,
            Some(AcceptEdits),
            Some(AcceptEdits),
        ),
        ("claude-code-sdk", None, Some(ReadOnly), None),
        (
            "claude-code-sdk",
            Some(WorkspaceWrite),
            Some(Plan),
            Some(Plan),
        ),
        (
            "antigravity-acp",
            Some(FullAccess),
            Some(Auto),
            Some(FullAccess),
        ),
        ("opencode-acp", Some(FullAccess), None, Some(ReadOnly)),
        ("opencode-acp", Some(Ask), Some(ReadOnly), Some(Ask)),
    ] {
        assert_eq!(
            turn_mode(binding, PINNED_CODEX_VERSION, true, chat, default),
            expected,
            "{binding} chat={chat:?} default={default:?}"
        );
    }
}

#[test]
fn the_harness_settings_start_mode_is_the_default_where_the_binding_lists_it() {
    for (binding, start, expected) in [
        ("claude-code-sdk", "plan", Plan),
        ("claude-code-sdk", "default", Ask),
        ("claude-code-sdk", "bypassPermissions", Auto),
        ("claude-code-sdk", "dontAsk", Auto),
        ("antigravity-acp", "auto", Auto),
        ("codex-app-server", "plan", ReadOnly),
    ] {
        let modes = starting_access_modes(binding, PINNED_CODEX_VERSION, true, Some(start));
        assert_eq!(
            ids(modes.into_iter().filter(|mode| mode.fallback).collect()),
            [expected],
            "{binding} {start}"
        );
    }
    let admitted =
        starting_access_modes("claude-code-sdk", PINNED_CODEX_VERSION, true, Some("plan"));
    assert_eq!(
        resolve_turn_among(&admitted, None, None).map(|turn| turn.applied),
        Some(Plan)
    );
    assert_eq!(
        resolve_turn_among(&admitted, None, Some(AcceptEdits)).map(|turn| turn.applied),
        Some(AcceptEdits)
    );
}

#[test]
fn pi_offers_more_than_read_only_only_with_its_bridge_and_says_why_not() {
    assert_eq!(
        ids(admitted_modes("pi-rpc", true, Ok(()))),
        [ReadOnly, WorkspaceWrite, Ask, AcceptEdits, FullAccess]
    );
    assert_eq!(ids(admitted_modes("pi-rpc", false, Ok(()))), [ReadOnly]);
    for (reason, explained) in [
        (Unavailable::Missing, true),
        (Unavailable::Modified, true),
        (Unavailable::UnsupportedVersion, false),
    ] {
        let modes = admitted_modes("pi-rpc", true, Err(reason));
        assert_eq!(
            modes[0]
                .description
                .contains("bridge is missing or altered"),
            explained,
            "{reason:?}"
        );
        assert_eq!(ids(modes), [ReadOnly], "{reason:?}");
    }
}

#[test]
fn dispatch_errors_read_as_sentences_for_the_user() {
    use crate::service::{CodexSessionError, SessionDispatchError};
    let message = |error| SessionDispatchError::Operation(error).user_message();
    let recovery = message(CodexSessionError::Recovery);
    assert!(!recovery.contains("Operation(") && !recovery.contains("Recovery"));
    assert!(
        message(CodexSessionError::DeliveryUnknown).contains("may have already been delivered")
    );
    assert_eq!(
        message(CodexSessionError::PromptRefused("custom refusal")),
        "custom refusal"
    );
}

#[test]
fn antigravity_full_access_sets_its_launch_flag_and_a_switch_relaunches_only_an_idle_runtime() {
    use crate::service::registry::{BindingProjectRoot, BindingRegistry, StandardAcpProjectRoots};
    use crate::service::{AcpService, CodexSessionError, SessionDispatchError};
    use crate::test_support::{
        block_on, create_project_with_chat,
        idle_engine::{IdleEngine, Shutdown},
        open_database, prepare_turn,
    };
    use sage_acp_protocol::{
        contract::{
            ClientIntentId, ProjectGeneration, RuntimeEpoch, SageChatId, SageProjectId, SageRootId,
        },
        intent::BindingId,
        scheduler::RuntimeOwner,
    };
    use sage_acp_runtime::{HostPromptIntent, RuntimeHost};
    use sage_acp_store::{ActivateSessionCommand, StartSessionCommand};
    use sage_binding_acp::{ANTIGRAVITY_BINDING_ID, AntigravityBindingRegistration};
    use sage_project::ProjectRootAuthority;
    use std::sync::Arc;

    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-svc-agy-access");
    let root_path = temp.path().canonicalize().unwrap();
    let exe = root_path.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    std::fs::write(&exe, b"synthetic-agy-svc").unwrap();
    let database = open_database(std::path::Path::new(":memory:")).unwrap();
    let project = create_project_with_chat(&database, &root_path);
    let project_id = SageProjectId::parse(project.id).unwrap();
    let root_id = SageRootId::parse(project.root_id).unwrap();
    let chat_id = SageChatId::parse(project.chat_id).unwrap();
    let registry = Arc::new(BindingRegistry::new_with_antigravity_for_test(
        sage_binding_codex::startup_codex_binding_registration(),
        AntigravityBindingRegistration::admitted_for_test(&exe, "1.5.30"),
    ));
    let service = AcpService::new_with_registry_for_test(database, registry).unwrap();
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
    let started = block_on(
        service.start_session(
            service.resolve_session_binding(&binding_id).unwrap(),
            &make_root(),
            StartSessionCommand::for_test(
                project_id.clone(),
                chat_id.clone(),
                ANTIGRAVITY_BINDING_ID,
            )
            .revision(page.projection_revision),
        ),
    )
    .expect("start session");

    for (turn_access, launch_override, full_access) in [
        (None, Some(false), false),
        (None, Some(true), true),
        (Some(Auto), None, false),
        (Some(FullAccess), None, true),
    ] {
        if let Some(mode) = turn_access {
            service.set_harness_turn_access(Arc::new(move |_| {
                Some((mode, session_mode(ANTIGRAVITY_BINDING_ID, mode), false))
            }));
        }
        let admitted = service.resolve_session_binding(&binding_id).unwrap();
        let artifact_digest = admitted.identity().artifact_digest.to_owned();
        let launch = service
            .prepare_session_activation_override_args_for_test(
                admitted,
                ActivateSessionCommand {
                    owner: RuntimeOwner {
                        project_id: project_id.clone(),
                        chat_id: chat_id.clone(),
                        session_id: started.session_id.clone(),
                        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    },
                    expected_projection_revision: started.projection_revision,
                    client_intent_id: ClientIntentId::new(),
                    artifact_digest,
                    now_millis: sage_core::time::now_millis(),
                },
                make_root(),
                launch_override,
            )
            .unwrap();
        let mut args = vec!["acp".to_owned()];
        args.extend(full_access.then(|| "--dangerously-skip-permissions".to_owned()));
        assert_eq!(
            launch,
            (full_access, args),
            "turn access {turn_access:?}, override {launch_override:?}"
        );
    }

    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let tree = service.reserve_tree_for_test(owner.clone());
    let turn_guard = tree.reserve_turn().expect("reserve turn");
    let engine = IdleEngine {
        tree: Some(tree),
        ..Default::default()
    };
    let host = RuntimeHost::start_with_shutdown_recovery(engine, Arc::new(Shutdown)).unwrap();
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::new(host));
    let recycle = |access_mode| {
        service.recycle_for_access_mode_if_needed(
            &binding_id,
            HostPromptIntent {
                command: prepare_turn(&owner),
                access_mode,
            },
        )
    };
    let unchanged = recycle(Auto).expect("the running mode keeps its runtime");
    assert_eq!(unchanged.command.owner.runtime_epoch, owner.runtime_epoch);
    assert!(service.holds_lane_for_test(&owner));

    let refused = recycle(FullAccess)
        .err()
        .expect("a running turn blocks the switch");
    assert!(matches!(
        refused.error,
        SessionDispatchError::Operation(CodexSessionError::PromptRefused(_))
    ));
    assert!(service.holds_lane_for_test(&owner));

    turn_guard.abort_before_durable_commit().unwrap();
    let _ = recycle(FullAccess);
    assert!(
        !service.holds_lane_for_test(&owner),
        "the previous runtime is released before the relaunch"
    );
}
