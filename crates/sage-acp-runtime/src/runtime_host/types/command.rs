use super::*;

const PASSIVE_RPC_DEADLINE_MS: u64 = 5_000;

impl HostCommand {
    pub(in crate::runtime_host) fn deadline_millis(&self) -> u64 {
        use sage_core::limits::LIMITS;
        match self {
            Self::NativeRpc(intent) if intent.answers_at_once() => PASSIVE_RPC_DEADLINE_MS,
            Self::Activate(_) => LIMITS.deadlines_ms.initialize,
            Self::Cancel(_) => LIMITS.deadlines_ms.tree_termination,
            Self::TurnStarted { .. }
            | Self::Terminal { .. }
            | Self::BeginClose(_)
            | Self::FinishClose(_)
            | Self::RecoverClose(_)
            | Self::AcceptDurableCompleted
            | Self::BeginPark
            | Self::FinishPark
            | Self::Shutdown => sage_acp_core::close_budget_ms(),
            Self::ConfigureSession(_)
            | Self::ConfigureNextTurn(_)
            | Self::NativeRpc(_)
            | Self::ResolvePermission { .. }
            | Self::PreparePrompt(_)
            | Self::DispatchPrompt { .. }
            | Self::Steer(_)
            | Self::ProjectSwitched(_)
            | Self::State => LIMITS.deadlines_ms.ordinary_rpc,
        }
    }

    pub(in crate::runtime_host) fn carries_prompt(&self) -> bool {
        matches!(self, Self::PreparePrompt(_) | Self::Steer(_))
    }

    pub(in crate::runtime_host) fn is_control(&self) -> bool {
        !matches!(
            self,
            Self::ConfigureSession(_)
                | Self::ConfigureNextTurn(_)
                | Self::NativeRpc(_)
                | Self::Activate(_)
                | Self::PreparePrompt(_)
                | Self::DispatchPrompt { .. }
                | Self::Steer(_)
                | Self::ProjectSwitched(_)
        )
    }

    pub(in crate::runtime_host) fn actual_bytes(&self) -> usize {
        match self {
            Self::ConfigureSession(intent) | Self::ConfigureNextTurn(intent) => {
                intent.actual_bytes()
            }
            Self::NativeRpc(intent) => intent.actual_bytes(),
            Self::ResolvePermission {
                owner, request_id, ..
            } => owner_bytes(owner) + request_id.as_str().len() + 1,
            Self::Activate(owner) => owner_bytes(owner),
            Self::PreparePrompt(intent) => intent.actual_bytes(),
            Self::DispatchPrompt { owner, turn_id } | Self::TurnStarted { owner, turn_id } => {
                owner_bytes(owner) + turn_id.as_str().len()
            }
            Self::Steer(intent) => intent.actual_bytes(),
            Self::Cancel(intent) => intent.actual_bytes(),
            Self::BeginClose(intent) | Self::FinishClose(intent) | Self::RecoverClose(intent) => {
                close_bytes(&intent.command)
            }
            Self::Terminal { owner, cursor } => {
                owner_bytes(owner) + cursor.turn_id().as_str().len() + 32
            }
            Self::ProjectSwitched(project) => project.as_str().len(),
            Self::State
            | Self::AcceptDurableCompleted
            | Self::BeginPark
            | Self::FinishPark
            | Self::Shutdown => 1,
        }
    }
}
