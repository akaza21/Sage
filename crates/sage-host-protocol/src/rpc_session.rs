use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::codex_protocol::ChildTranscriptSnapshot;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::scheduler::RuntimeOwner;
use serde::{Deserialize, Serialize};

use crate::rpc_project::ProjectOp;

pub use crate::event::{
    WireHarnessInstallProgress, WireHarnessInstallProgress as WireHarnessInstallStatus,
    WireHarnessInstallState, WireHarnessInstallState as HarnessInstallState,
    WireSessionImportProgress, WireSessionImportProgress as WireSessionImportStatus,
    WireSessionImportState, WireSessionImportState as SessionImportState,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireImportHarnessScan {
    pub harness_id: String,
    pub display_name: String,
    pub total_found: u32,
    pub new_count: u32,
    pub already_imported: u32,
    pub purged_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireImportScanSummary {
    pub harnesses: Vec<WireImportHarnessScan>,
    pub total_new: u32,
    pub headroom_reached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRewoundPicture {
    pub media_type: String,
    #[serde(with = "crate::b64_bytes")]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionOpRequest {
    RenameChat {
        project_id: String,
        chat_id: String,
        title: String,
    },
    TogglePin {
        project_id: String,
        chat_id: String,
    },
    SetAccessMode {
        project_id: String,
        chat_id: String,
        binding_id: Option<String>,
        access_mode: SessionAccessMode,
    },
    ChangeGoal {
        project_id: String,
        chat_id: String,
        session_id: String,
        change: WireGoalChange,
    },
    StopActivity {
        owner: RuntimeOwner,
        activity_key: String,
    },
    ListBackgroundTerminals {
        owner: RuntimeOwner,
    },
    StopBackgroundTerminal {
        owner: RuntimeOwner,
        handle: String,
    },
    ReadChildTranscript {
        owner: RuntimeOwner,
        item_id: String,
        child_thread_id: String,
    },
    ReadSentTurn {
        session_id: String,
        turn_id: String,
        message_id: String,
    },
    StartHarnessSignIn {
        harness_id: String,
    },
    StartHarnessLogin {
        harness_id: String,
    },
    FinishHarnessLogin {
        login_id: String,
        code: Option<LoginCode>,
    },
    CancelHarnessLogin {
        login_id: String,
    },
    ScanImportableSessions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harnesses: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_ids: Option<Vec<String>>,
    },
    StartSessionImport {
        harnesses: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_ids: Option<Vec<String>>,
        #[serde(default)]
        create_missing_projects: bool,
        #[serde(default)]
        include_deleted: bool,
    },
    GetSessionImportStatus,
    CancelSessionImport {
        job_id: String,
    },
    InstallHarness {
        harness_id: String,
    },
    CancelHarnessInstall {
        install_id: String,
    },
    Project {
        project: ProjectOp,
    },
}

impl SessionOpRequest {
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::RenameChat { .. } => "sessionOp.renameChat",
            Self::TogglePin { .. } => "sessionOp.togglePin",
            Self::SetAccessMode { .. } => "sessionOp.setAccessMode",
            Self::ChangeGoal { .. } => "sessionOp.changeGoal",
            Self::StopActivity { .. } => "sessionOp.stopActivity",
            Self::ListBackgroundTerminals { .. } => "sessionOp.listBackgroundTerminals",
            Self::StopBackgroundTerminal { .. } => "sessionOp.stopBackgroundTerminal",
            Self::ReadChildTranscript { .. } => "sessionOp.readChildTranscript",
            Self::ReadSentTurn { .. } => "sessionOp.readSentTurn",
            Self::StartHarnessSignIn { .. } => "sessionOp.startHarnessSignIn",
            Self::StartHarnessLogin { .. } => "sessionOp.startHarnessLogin",
            Self::FinishHarnessLogin { .. } => "sessionOp.finishHarnessLogin",
            Self::CancelHarnessLogin { .. } => "sessionOp.cancelHarnessLogin",
            Self::ScanImportableSessions { .. } => "sessionOp.scanImportableSessions",
            Self::StartSessionImport { .. } => "sessionOp.startSessionImport",
            Self::GetSessionImportStatus => "sessionOp.getSessionImportStatus",
            Self::CancelSessionImport { .. } => "sessionOp.cancelSessionImport",
            Self::InstallHarness { .. } => "sessionOp.installHarness",
            Self::CancelHarnessInstall { .. } => "sessionOp.cancelHarnessInstall",
            Self::Project { .. } => "sessionOp.project",
        }
    }
}

/// The code a person pastes to finish a sign-in. It never appears in debug output.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LoginCode(pub String);

impl std::fmt::Debug for LoginCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginCode(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessLogin {
    pub login_id: String,
    pub link: String,
    pub one_time_code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireGoalChange {
    Pause,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBackgroundTerminal {
    pub handle: String,
    pub command: String,
    pub cwd: Option<SafeResourceLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SessionOpResponse {
    Done,
    BackgroundTerminals(Vec<WireBackgroundTerminal>),
    ChildTranscript(ChildTranscriptSnapshot),
    ChildTranscriptTooLarge,
    SentTurn {
        access_mode: Option<SessionAccessMode>,
        pictures: Vec<WireRewoundPicture>,
    },
    HarnessSignedIn,
    HarnessLogin(HarnessLogin),
    RunInTerminal {
        command: String,
        hint: String,
    },
    ImportScan(WireImportScanSummary),
    SessionImportStatus(WireSessionImportStatus),
    HarnessInstallStarted(WireHarnessInstallStatus),
    Value {
        json: serde_json::Value,
    },
}
