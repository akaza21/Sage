use crate::service::registry::access::{
    access_modes, effective_mode, governs_session_modes, lists_mode, starting_access_modes,
    turn_mode,
};
use sage_acp_core::{Unavailable, admitted_modes, session_mode, turn_among};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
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
    use SessionAccessMode::{FullAccess, ReadOnly, WorkspaceWrite};
    assert_eq!(
        ids(PINNED_CODEX_VERSION),
        [ReadOnly, WorkspaceWrite, FullAccess]
    );
    assert_eq!(
        ids(&format!("{major}.{minor}.{}", patch + 1)),
        [ReadOnly, WorkspaceWrite, FullAccess]
    );
    assert_eq!(ids(&format!("{major}.{}.0", minor - 1)), [ReadOnly]);
    assert_eq!(ids("0.166.9"), [ReadOnly]);
    assert_eq!(ids("0.167.0-rc.1"), [ReadOnly]);
    assert_eq!(ids("0.170.0"), [ReadOnly, WorkspaceWrite, FullAccess]);
    assert_eq!(ids("0.175.0"), [ReadOnly, WorkspaceWrite, FullAccess]);
    assert_eq!(ids("1.0.0"), [ReadOnly]);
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
        Some(ReadOnly)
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
            vec!["readOnly", "workspaceWrite", "fullAccess"],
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
            let default = if modes.contains(&"auto") {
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
fn pi_offers_workspace_edits_only_with_its_bridge_and_says_why_not() {
    use SessionAccessMode::{ReadOnly, WorkspaceWrite};
    let modes = |bridge| {
        admitted_modes("pi-rpc", true, bridge)
            .into_iter()
            .map(|mode| (mode.id, mode.description))
            .collect::<Vec<_>>()
    };
    let available = modes(Ok(()));
    assert_eq!(
        available.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![ReadOnly, WorkspaceWrite]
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
fn antigravity_access_modes_govern_native_acp_modes_without_full_access() {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite};
    let registry = crate::service::registry::BindingRegistry::default();
    assert_eq!(
        governs_session_modes(&registry, "antigravity-acp"),
        Some(true)
    );
    let wire = serde_json::to_value(access_modes("antigravity-acp", "1.5.19", true)).unwrap();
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
        ]
    );
    for (mode, native) in [
        (Ask, Some("default")),
        (AcceptEdits, Some("accept-edits")),
        (Plan, Some("plan")),
        (Auto, Some("auto")),
        (FullAccess, None),
        (ReadOnly, None),
        (WorkspaceWrite, None),
    ] {
        assert_eq!(session_mode("antigravity-acp", mode), native, "{mode:?}");
    }
    assert!(lists_mode(&registry, "antigravity-acp", Ask));
    assert!(lists_mode(&registry, "antigravity-acp", AcceptEdits));
    assert!(lists_mode(&registry, "antigravity-acp", Plan));
    assert!(lists_mode(&registry, "antigravity-acp", Auto));
    assert!(!lists_mode(&registry, "antigravity-acp", FullAccess));
    assert!(!lists_mode(&registry, "antigravity-acp", ReadOnly));
    assert_eq!(
        effective_mode("antigravity-acp", "1.5.19", None, true),
        Some(Auto)
    );
    assert_eq!(
        effective_mode("antigravity-acp", "1.5.19", Some(FullAccess), true),
        None
    );
}
