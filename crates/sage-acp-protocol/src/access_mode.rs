use sage_core::text_enum;
use serde::{Deserialize, Serialize};

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum SessionAccessMode {
        ReadOnly => "readOnly",
        Ask => "ask",
        WorkspaceWrite => "workspaceWrite",
        /// File edits are approved without asking; other tools still ask.
        AcceptEdits => "acceptEdits",
        /// The harness plans and does not change files.
        Plan => "plan",
        /// The harness approves actions it judges safe and asks about the rest.
        Auto => "auto",
        /// Every action runs without asking. Granted per chat session after an
        /// explicit confirmation; never a stored default.
        FullAccess => "fullAccess",
    }
}

impl SessionAccessMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Read-only",
            Self::Ask => "Supervised",
            Self::WorkspaceWrite => "Workspace edits",
            Self::AcceptEdits => "Auto-accept edits",
            Self::Plan => "Plan",
            Self::Auto => "Auto",
            Self::FullAccess => "Full access",
        }
    }

    /// A mode requiring confirmation cannot be a stored default: it would reach every new chat without that confirmation.
    pub fn is_default_eligible(self) -> bool {
        !self.needs_confirmation()
    }

    /// Only Full access runs every action unchecked, so only it takes a confirmed token; Auto
    /// still has the harness judge each action and may be a default.
    pub fn needs_confirmation(self) -> bool {
        matches!(self, Self::FullAccess)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessModeCapability {
    pub id: SessionAccessMode,
    pub label: String,
    pub description: String,
    pub fallback: bool,
    /// The harness session mode this access mode selects. The composer offers
    /// the mode only while the live session advertises this id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_mode_id: Option<String>,
}
