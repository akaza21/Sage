use std::sync::Arc;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessBrand;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildOwnerRef {
    pub project_id: String,
    pub chat_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildTurnRequest {
    pub project_id: String,
    pub chat_id: String,
    pub binding_id: Option<String>,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub access_mode: Option<SessionAccessMode>,
    pub prompt: String,
    pub client_intent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildSteerRequest {
    pub project_id: String,
    pub chat_id: String,
    pub prompt: String,
    pub client_message_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchMode {
    StartedTurn,
    Steered,
    Queued,
}

impl DispatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartedTurn => "startedTurn",
            Self::Steered => "steered",
            Self::Queued => "queued",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchReceipt {
    pub receipt_id: String,
    pub mode: DispatchMode,
    pub queue_position: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedModel {
    pub model_id: String,
    pub display_name: String,
    pub efforts: Vec<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedHarness {
    pub harness_id: String,
    pub brand: Option<HarnessBrand>,
    pub display_name: String,
    pub default_model_id: Option<String>,
    pub models: Vec<AdmittedModel>,
    pub active_turn_steer: bool,
    pub images: bool,
}

impl AdmittedHarness {
    pub(super) fn model(&self, model_id: Option<&str>) -> Option<&AdmittedModel> {
        self.models
            .iter()
            .find(|model| Some(model.model_id.as_str()) == model_id)
    }
}

pub(super) fn find_harness<'a>(
    harnesses: &'a [AdmittedHarness],
    harness_id: Option<&str>,
) -> Option<&'a AdmittedHarness> {
    harnesses
        .iter()
        .find(|harness| Some(harness.harness_id.as_str()) == harness_id)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunnerError {
    #[error("Child chat queue is full.")]
    QueueFull,
    #[error("Live process tree capacity reached.")]
    CapLiveTrees,
    #[error("Mid-turn steering is not supported or active for this session.")]
    SteerUnsupported,
    #[error("Target chat is busy with an active turn.")]
    Busy,
    #[error("Harness launch failed: {0}")]
    LaunchFailed(String),
    #[error("Runtime dispatch unavailable: {0}")]
    Unavailable(String),
}

pub trait ChildRunner: Send + Sync + 'static {
    fn start_turn(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError>;
    fn steer(&self, req: ChildSteerRequest) -> Result<DispatchReceipt, RunnerError>;
    fn enqueue(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError>;
    fn cancel(&self, owner: ChildOwnerRef) -> Result<(), RunnerError>;
    fn admitted_harnesses(&self) -> Vec<AdmittedHarness>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationNotice {
    pub project_id: String,
    pub parent_chat_id: String,
}

pub type DelegationNoticeSink = Arc<dyn Fn(DelegationNotice) + Send + Sync>;
