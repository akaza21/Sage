use std::sync::atomic::{AtomicBool, Ordering};

use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};

pub const CODEX_ASK_NATIVE_APPROVAL_PROVEN: bool = true;
pub const CODEX_REFUSES_EDITS_START: &str =
    "Codex can't edit files here in this mode, because its own Windows sandbox is off.";
pub const CODEX_REFUSES_EDITS: &str = if CODEX_ASK_NATIVE_APPROVAL_PROVEN {
    "Codex can't edit files here in this mode, because its own Windows sandbox is off. Accept edits asks you first instead."
} else {
    CODEX_REFUSES_EDITS_START
};
pub const CODEX_ASKS_FOR_EDITS: &str = "Codex asks before each edit and command here, because its own Windows sandbox is off. What you allow runs without a sandbox.";
pub const CODEX_REVIEWS_EDITS: &str = "Codex reviews each edit and command here itself, because its own Windows sandbox is off. What it approves runs without a sandbox.";
pub const CODEX_ASKING_MODES: [SessionAccessMode; 3] = [
    SessionAccessMode::Ask,
    SessionAccessMode::AcceptEdits,
    SessionAccessMode::Auto,
];
pub const BRIDGE_PI_VERSION: &str = "1.5.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unavailable {
    #[error("the Sage bridge needs Pi {BRIDGE_PI_VERSION} or later")]
    UnsupportedVersion,
    #[error("this Sage build is missing its Pi bridge resource")]
    Missing,
    #[error("this Sage build's Pi bridge resource does not match the pinned bytes")]
    Modified,
}

static CODEX_ASKING_HELD_BACK: AtomicBool = AtomicBool::new(false);

pub fn hold_back_codex_asking(held: bool) {
    CODEX_ASKING_HELD_BACK.store(held, Ordering::Release);
}

pub fn codex_offers_asking() -> bool {
    CODEX_ASK_NATIVE_APPROVAL_PROVEN && !CODEX_ASKING_HELD_BACK.load(Ordering::Acquire)
}

pub fn child_can_use(binding: &str, mode: SessionAccessMode) -> bool {
    binding != "codex-app-server"
        || !matches!(
            mode,
            SessionAccessMode::AcceptEdits | SessionAccessMode::Auto
        )
}

pub fn usable_saved_mode(binding: &str, saved: SessionAccessMode) -> SessionAccessMode {
    if binding == "codex-app-server"
        && CODEX_ASKING_HELD_BACK.load(Ordering::Acquire)
        && CODEX_ASKING_MODES.contains(&saved)
    {
        SessionAccessMode::ReadOnly
    } else {
        saved
    }
}

const PI_READ_ONLY: &[(SessionAccessMode, &str, &str)] = &[(
    SessionAccessMode::ReadOnly,
    "Read-only",
    "Read-only tools only; workspace editing is not admitted.",
)];

/// Before each prompt Sage selects `session_mode` through the binding's session-config path,
/// and a mode the live session does not advertise is refused, never approximated.
#[derive(Debug, Clone, Copy)]
pub struct NativeAccessMode {
    pub id: SessionAccessMode,
    pub label: &'static str,
    pub description: &'static str,
    pub session_mode: &'static str,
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
        description: "Plan without modifying workspace files; read-only list and search tools run without asking.",
        session_mode: "plan",
    },
    NativeAccessMode {
        id: SessionAccessMode::Auto,
        label: "Auto",
        description: "Approve edits and safe commands; asks before external MCP tools and irreversible actions.",
        session_mode: "auto",
    },
    NativeAccessMode {
        id: SessionAccessMode::FullAccess,
        label: "Full access",
        description: "Runs all tools, commands, and MCP calls without asking.",
        session_mode: "auto",
    },
];

const ASK: NativeAccessMode = NativeAccessMode {
    id: SessionAccessMode::Ask,
    label: "Ask each time",
    description: "Review each permission request; no filesystem sandbox.",
    session_mode: "default",
};
const ACCEPT_EDITS: NativeAccessMode = NativeAccessMode {
    id: SessionAccessMode::AcceptEdits,
    label: "Accept edits",
    description: "File edits run without asking; other tools still ask. No filesystem sandbox.",
    session_mode: "acceptEdits",
};
const PLAN: NativeAccessMode = NativeAccessMode {
    id: SessionAccessMode::Plan,
    label: "Plan",
    description: "Claude plans without changing files and asks before it starts.",
    session_mode: "plan",
};
const AUTO: NativeAccessMode = NativeAccessMode {
    id: SessionAccessMode::Auto,
    label: "Auto",
    description: "Claude runs the actions it judges safe and asks about the rest. No filesystem sandbox.",
    session_mode: "auto",
};
const FULL_ACCESS: NativeAccessMode = NativeAccessMode {
    id: SessionAccessMode::FullAccess,
    label: "Bypass permissions",
    description: "Runs all tools and commands without asking. No filesystem sandbox.",
    session_mode: "bypassPermissions",
};

pub const CLAUDE_SDK_ACCESS_MODES: &[NativeAccessMode] =
    &[ASK, ACCEPT_EDITS, PLAN, AUTO, FULL_ACCESS];

/// The curated binding's native access modes.
pub fn native_access_modes(binding: &str) -> &'static [NativeAccessMode] {
    match binding {
        "claude-code-sdk" => CLAUDE_SDK_ACCESS_MODES,
        "antigravity-acp" => ANTIGRAVITY_ACCESS_MODES,
        _ => &[],
    }
}

pub fn plans_in_read_only(binding: &str) -> bool {
    binding == "codex-app-server"
}

pub fn session_mode(binding: &str, mode: SessionAccessMode) -> Option<&'static str> {
    native_access_modes(binding)
        .iter()
        .find(|native| native.id == mode)
        .map(|native| native.session_mode)
}

pub fn admitted_modes(
    binding: &str,
    characterised: bool,
    pi_bridge: Result<(), Unavailable>,
) -> Vec<AccessModeCapability> {
    use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, ReadOnly, WorkspaceWrite};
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
                "Codex asks before each command and edit.",
            ),
            (
                AcceptEdits,
                "Accept edits",
                "Edits and commands inside the workspace and temp folders run without asking; Codex asks before anything else.",
            ),
            (
                Auto,
                "Auto",
                "Like Accept edits, but Codex reviews anything else itself instead of asking.",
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
                    "Ask before each verified workspace edit or shell command; read-only commands run without asking.",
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
            binding != "codex-app-server"
                || !CODEX_ASKING_MODES.contains(id)
                || codex_offers_asking()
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

pub fn effective_among(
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessDowngradeReason {
    NotAdmittedByHarness,
    FallbackToDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessDowngrade {
    pub chosen: SessionAccessMode,
    pub applied: SessionAccessMode,
    pub reason: AccessDowngradeReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTurnAccess {
    pub applied: SessionAccessMode,
    pub downgrade: Option<AccessDowngrade>,
}

pub fn resolve_turn_among(
    admitted: &[AccessModeCapability],
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<ResolvedTurnAccess> {
    if let Some(chosen) = chat
        && effective_among(admitted, Some(chosen)) == Some(chosen)
    {
        return Some(ResolvedTurnAccess {
            applied: chosen,
            downgrade: None,
        });
    }
    let applied = effective_among(admitted, default)?;
    let downgrade = match (chat, default) {
        (Some(chosen), _) if chosen != applied => Some(AccessDowngrade {
            chosen,
            applied,
            reason: AccessDowngradeReason::NotAdmittedByHarness,
        }),
        (None, Some(chosen)) if chosen != applied => Some(AccessDowngrade {
            chosen,
            applied,
            reason: AccessDowngradeReason::FallbackToDefault,
        }),
        _ => None,
    };
    Some(ResolvedTurnAccess { applied, downgrade })
}

pub fn turn_among(
    admitted: &[AccessModeCapability],
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    resolve_turn_among(admitted, chat, default).map(|resolved| resolved.applied)
}

#[path = "access_policy/turn_grant.rs"]
mod turn_grant;
pub use turn_grant::HarnessTurnAccessRegistry;
