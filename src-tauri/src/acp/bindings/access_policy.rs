use super::pi::bridge::install::Unavailable;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};

pub(crate) const CODEX_ASK_NATIVE_APPROVAL_PROVEN: bool = false;

const PI_READ_ONLY: &[(SessionAccessMode, &str, &str)] = &[(
    SessionAccessMode::ReadOnly,
    "Read-only",
    "Read-only tools only; workspace editing is not admitted.",
)];

/// Before each prompt Sage selects `session_mode` through the binding's session-config path,
/// and a mode the live session does not advertise is refused, never approximated.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NativeAccessMode {
    pub(crate) id: SessionAccessMode,
    pub(crate) label: &'static str,
    pub(crate) description: &'static str,
    pub(crate) session_mode: &'static str,
}

pub(crate) const ANTIGRAVITY_ACCESS_MODES: &[NativeAccessMode] = &[
    NativeAccessMode {
        id: SessionAccessMode::Ask,
        label: "Ask each time",
        description: "Review permission requests before tool execution.",
        session_mode: "default",
    },
    NativeAccessMode {
        id: SessionAccessMode::AcceptEdits,
        label: "Accept edits",
        description: "File edits apply automatically; commands and other tools still ask.",
        session_mode: "accept-edits",
    },
    NativeAccessMode {
        id: SessionAccessMode::Plan,
        label: "Plan",
        description: "Plan without modifying workspace files.",
        session_mode: "plan",
    },
    NativeAccessMode {
        id: SessionAccessMode::Auto,
        label: "Auto",
        description: "Antigravity runs actions judged safe inside the OS sandbox and asks for the rest.",
        session_mode: "auto",
    },
];

/// The curated binding's native access modes.
fn native_access_modes(binding: &str) -> &'static [NativeAccessMode] {
    match binding {
        "claude-code-sdk" => super::claude::CLAUDE_SDK_ACCESS_MODES,
        "antigravity-acp" => ANTIGRAVITY_ACCESS_MODES,
        _ => &[],
    }
}

pub(crate) fn session_mode(binding: &str, mode: SessionAccessMode) -> Option<&'static str> {
    native_access_modes(binding)
        .iter()
        .find(|native| native.id == mode)
        .map(|native| native.session_mode)
}

#[cfg(test)]
pub(crate) fn access_modes(
    binding: &str,
    version: &str,
    characterised: bool,
) -> Vec<AccessModeCapability> {
    starting_access_modes(binding, version, characterised, None)
}

/// `start_mode` is the harness session mode the person's own harness settings start a session
/// in. It is the default when the binding lists it as a mode that may be a default.
pub(crate) fn starting_access_modes(
    binding: &str,
    version: &str,
    characterised: bool,
    start_mode: Option<&str>,
) -> Vec<AccessModeCapability> {
    let mut modes = binding_access_modes(binding, version, characterised);
    let configured = |mode: &AccessModeCapability| {
        start_mode.is_some()
            && mode.session_mode_id.as_deref() == start_mode
            && mode.id.is_default_eligible()
    };
    if let Some(start) = modes.iter().position(configured) {
        for (index, mode) in modes.iter_mut().enumerate() {
            mode.fallback = index == start;
        }
    }
    modes
}

fn binding_access_modes(
    binding: &str,
    version: &str,
    characterised: bool,
) -> Vec<AccessModeCapability> {
    let pi_bridge = match binding {
        "pi-rpc" => super::pi::bridge::install::installed(version).map(drop),
        _ => Err(Unavailable::UnsupportedVersion),
    };
    let characterised = characterised
        && (binding != "codex-app-server"
            || sage_acp_protocol::codex_compatibility::observed_capabilities(version)
                .access_policy);
    admitted_modes(binding, characterised, pi_bridge)
}

pub(crate) fn admitted_modes(
    binding: &str,
    characterised: bool,
    pi_bridge: Result<(), Unavailable>,
) -> Vec<AccessModeCapability> {
    use SessionAccessMode::{Ask, FullAccess, ReadOnly, WorkspaceWrite};
    let native = native_access_modes(binding);
    if !native.is_empty() {
        // A harness that offers Auto starts new chats in it; any other starts in its first mode.
        let default = native
            .iter()
            .position(|mode| mode.id == SessionAccessMode::Auto)
            .unwrap_or(0);
        return native
            .iter()
            .enumerate()
            .map(|(index, mode)| AccessModeCapability {
                id: mode.id,
                label: mode.label.into(),
                description: mode.description.into(),
                fallback: index == default && mode.id.is_default_eligible(),
                session_mode_id: Some(mode.session_mode.into()),
            })
            .collect();
    }
    let rows: &[(SessionAccessMode, &str, &str)] = match binding {
        "codex-app-server" if characterised => &[
            (
                ReadOnly,
                "Read-only",
                "Read workspace files; no writes or network.",
            ),
            (
                WorkspaceWrite,
                "Workspace edits",
                "Edits and commands run without asking inside the workspace and temp folders; no network access.",
            ),
            (
                Ask,
                "Ask each time",
                "Review native approval requests; read-only sandbox with no network.",
            ),
            (
                FullAccess,
                "Full access",
                "Unrestricted edits, commands, and network access without asking.",
            ),
        ],
        "codex-app-server" => &[(
            ReadOnly,
            "Read-only",
            "Read workspace files; no writes or network.",
        )],
        "pi-rpc" if characterised => match pi_bridge {
            Ok(_) => &[
                (
                    ReadOnly,
                    "Read-only",
                    "Sage declines every Pi write and shell command.",
                ),
                (
                    WorkspaceWrite,
                    "Workspace edits",
                    "Ask before each verified workspace edit; shell commands are denied.",
                ),
            ],
            // Say why edits are off instead of quietly offering less.
            Err(Unavailable::Missing | Unavailable::Modified) => &[(
                ReadOnly,
                "Read-only",
                "Workspace edits are unavailable: this Sage build's Pi bridge is missing or altered.",
            )],
            Err(Unavailable::UnsupportedVersion) => PI_READ_ONLY,
        },
        "pi-rpc" => PI_READ_ONLY,
        "opencode-acp" => &[
            (
                ReadOnly,
                "Read-only",
                "Sage declines every permission request and file write.",
            ),
            (
                Ask,
                "Ask each time",
                "Review non-read tool permission requests before execution.",
            ),
            (
                WorkspaceWrite,
                "Workspace edits",
                "Auto-approve verified workspace edits; ask for other tools.",
            ),
        ],
        // A user-defined agent: Sage answers its permission requests and
        // stops a Turn whose agent runs a non-read tool without asking.
        "custom-acp" => &[
            (
                Ask,
                "Ask each time",
                "Review each permission request; a tool run without asking stops the Turn.",
            ),
            (
                ReadOnly,
                "Read-only",
                "Sage declines every permission request and file write.",
            ),
        ],
        _ => &[],
    };
    rows.iter()
        .filter(|(id, _, _)| {
            binding != "codex-app-server" || *id != Ask || CODEX_ASK_NATIVE_APPROVAL_PROVEN
        })
        .enumerate()
        .map(|(index, (id, label, description))| AccessModeCapability {
            id: *id,
            label: (*label).into(),
            description: (*description).into(),
            fallback: index == 0,
            session_mode_id: None,
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn effective_mode(
    binding: &str,
    version: &str,
    requested: Option<SessionAccessMode>,
    characterised: bool,
) -> Option<SessionAccessMode> {
    effective_among(&access_modes(binding, version, characterised), requested)
}

fn effective_among(
    admitted: &[AccessModeCapability],
    requested: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    admitted
        .iter()
        .find(|mode| Some(mode.id) == requested)
        .or_else(|| {
            admitted.iter().find(|mode| {
                mode.fallback && (requested.is_none() || mode.id == SessionAccessMode::ReadOnly)
            })
        })
        .map(|mode| mode.id)
}

/// A choice the binding cannot carry never lowers or raises the default.
#[cfg(test)]
pub(crate) fn turn_mode(
    binding: &str,
    version: &str,
    characterised: bool,
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    turn_among(
        &access_modes(binding, version, characterised),
        chat,
        default,
    )
}

fn turn_among(
    admitted: &[AccessModeCapability],
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    if let Some(chat) = chat
        && effective_among(admitted, Some(chat)) == Some(chat)
    {
        return Some(chat);
    }
    effective_among(admitted, default)
}

pub(crate) fn turn_mode_for_binding(
    registry: &super::registry::BindingRegistry,
    binding: &str,
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    let record = registry.route(binding).ok()?;
    let bound = record.bound_build()?;
    let admitted = starting_access_modes(
        record.access_policy_binding_id(),
        &bound.reported_version,
        bound.characterisation.runs_tested_features(),
        bound.start_mode,
    );
    turn_among(&admitted, chat, default)
}

pub(crate) fn offers_mode(
    registry: &super::registry::BindingRegistry,
    binding: &str,
    mode: SessionAccessMode,
) -> bool {
    turn_mode_for_binding(registry, binding, Some(mode), None) == Some(mode)
}

/// A chat may step down only to a mode in the routed binding's own table, even while its harness
/// is unavailable.
pub(crate) fn lists_mode(
    registry: &super::registry::BindingRegistry,
    binding: &str,
    mode: SessionAccessMode,
) -> bool {
    use SessionAccessMode::{Ask, FullAccess, ReadOnly, WorkspaceWrite};
    let Ok(record) = registry.route(binding) else {
        return false;
    };
    let policy = record.access_policy_binding_id();
    let native = native_access_modes(policy);
    if !native.is_empty() {
        return native.iter().any(|native| native.id == mode);
    }
    match policy {
        "codex-app-server" => {
            matches!(mode, ReadOnly | WorkspaceWrite | FullAccess)
                || (mode == Ask && CODEX_ASK_NATIVE_APPROVAL_PROVEN)
        }
        "opencode-acp" => matches!(mode, ReadOnly | Ask | WorkspaceWrite),
        "pi-rpc" => matches!(mode, ReadOnly | WorkspaceWrite),
        _ => false,
    }
}

/// When access is enforced through harness session modes, only the access path may change the
/// session mode. None when the binding cannot be routed, so the caller decides how to fail
/// closed.
pub(crate) fn governs_session_modes(
    registry: &super::registry::BindingRegistry,
    binding: &str,
) -> Option<bool> {
    registry
        .route(binding)
        .ok()
        .map(|record| !native_access_modes(record.access_policy_binding_id()).is_empty())
}

pub(crate) fn session_mode_for_binding(
    registry: &super::registry::BindingRegistry,
    binding: &str,
    mode: SessionAccessMode,
) -> Option<&'static str> {
    session_mode(
        registry.route(binding).ok()?.access_policy_binding_id(),
        mode,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
    use serde_json::json;

    #[test]
    fn only_schema_proven_codex_releases_offer_workspace_edits() {
        let [major, minor, patch] = PINNED_CODEX_VERSION
            .split('.')
            .map(|part| part.parse::<u32>().unwrap())
            .collect::<Vec<_>>()[..]
        else {
            panic!("the pinned version has three components");
        };
        let ids = |version: &str| {
            let characterised = crate::acp::bindings::characterisation::codex_characterisation(
                &format!("codex-cli {version}"),
            )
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
        assert_eq!(ids("0.170.0"), [ReadOnly, WorkspaceWrite, FullAccess]);
        assert_eq!(ids("0.170.1"), [ReadOnly]);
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
            serde_json::to_value(access_modes("codex-app-server", PINNED_CODEX_VERSION, true))
                .unwrap();
        assert_eq!(
            codex[1]["description"],
            "Edits and commands run without asking inside the workspace and temp folders; no network access."
        );
    }

    #[test]
    fn claude_sdk_access_modes_select_its_advertised_permission_modes() {
        use SessionAccessMode::{
            AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite,
        };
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
        let registry = crate::acp::bindings::registry::BindingRegistry::default();
        for binding in [
            "claude-code-sdk",
            crate::acp::bindings::claude::LEGACY_CLAUDE_BINDING_ID,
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
        use SessionAccessMode::{
            AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite,
        };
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
        // A start mode the picker lacks or that cannot be a default leaves Auto.
        assert_eq!(claude(Some("bypassPermissions")), Some(Auto));
        assert_eq!(claude(Some("dontAsk")), Some(Auto));
        // Codex and Pi start where they did before, whatever a start mode names.
        for start in [None, Some("plan"), Some("auto")] {
            assert_eq!(
                default("codex-app-server", PINNED_CODEX_VERSION, start),
                Some(ReadOnly)
            );
            assert_eq!(default("pi-rpc", "1", start), Some(ReadOnly));
            assert_eq!(default("opencode-acp", "1", start), Some(ReadOnly));
        }
        // The chat's choice, then the stored default, then the start mode.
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
        use SessionAccessMode::{
            AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite,
        };
        let registry = crate::acp::bindings::registry::BindingRegistry::default();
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
}
