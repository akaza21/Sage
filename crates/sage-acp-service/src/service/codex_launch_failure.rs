#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexLaunchSetupError {
    ActiveOperation,
    ControlRegistration,
    DriverAssembly,
    HostActivation,
    HostAssembly,
    Mailbox,
    PumpAssembly,
    RuntimeSlot,
    RuntimeConstruction,
    ProjectRoot,
    RunnerStartSpawn,
    RunnerStartStdoutReader,
    RunnerStartProcessExitWatcher,
    RunnerStartInitialize,
    RunnerStartApprovalBridge,
    RunnerStartSessionNew,
    RunnerStartSessionResume,
    RunnerStartSessionLoad,
    RunnerStartSessionNotFound,
    RunnerStartSignInRequired,
    RunnerStartActivationCommit,
    RunnerStartReadyHandoff,
    RunnerStartTimeout,
    RunnerStartUnexpected,
}

impl From<sage_acp_runtime::RunnerStartSubstep> for CodexLaunchSetupError {
    fn from(value: sage_acp_runtime::RunnerStartSubstep) -> Self {
        use sage_acp_runtime::RunnerStartSubstep;

        match value {
            RunnerStartSubstep::Spawn => Self::RunnerStartSpawn,
            RunnerStartSubstep::StdoutReader => Self::RunnerStartStdoutReader,
            RunnerStartSubstep::ProcessExitWatcher => Self::RunnerStartProcessExitWatcher,
            RunnerStartSubstep::Initialize => Self::RunnerStartInitialize,
            RunnerStartSubstep::ApprovalBridge => Self::RunnerStartApprovalBridge,
            RunnerStartSubstep::SessionNew => Self::RunnerStartSessionNew,
            RunnerStartSubstep::SessionResume => Self::RunnerStartSessionResume,
            RunnerStartSubstep::SessionLoad => Self::RunnerStartSessionLoad,
            RunnerStartSubstep::SessionNotFound => Self::RunnerStartSessionNotFound,
            RunnerStartSubstep::SignInRequired => Self::RunnerStartSignInRequired,
            RunnerStartSubstep::ActivationCommit => Self::RunnerStartActivationCommit,
            RunnerStartSubstep::ReadyHandoff => Self::RunnerStartReadyHandoff,
            RunnerStartSubstep::Timeout => Self::RunnerStartTimeout,
            RunnerStartSubstep::Unexpected => Self::RunnerStartUnexpected,
        }
    }
}

impl CodexLaunchSetupError {
    pub fn step(self) -> &'static str {
        match self {
            Self::ActiveOperation => "claiming the launch",
            Self::ControlRegistration => "registering session control",
            Self::DriverAssembly => "assembling the process driver",
            Self::HostActivation => "activating the runtime host",
            Self::HostAssembly => "assembling the runtime host",
            Self::Mailbox => "opening the driver mailbox",
            Self::PumpAssembly => "assembling the adapter pump",
            Self::RuntimeSlot => "claiming a live runtime slot",
            Self::ProjectRoot => "opening the project folder (it is missing, moved or changed)",
            Self::RuntimeConstruction => {
                "preparing the harness (its installed files or the project folder are missing or changed)"
            }
            Self::RunnerStartSpawn => "starting the harness process",
            Self::RunnerStartStdoutReader => "reading the harness output",
            Self::RunnerStartProcessExitWatcher => "watching the harness process",
            Self::RunnerStartInitialize => "initializing the harness",
            Self::RunnerStartApprovalBridge => {
                "initializing the approval bridge (missing or mismatched handshake; no prompt sent)"
            }
            Self::RunnerStartSessionNew => "starting a new harness session",
            Self::RunnerStartSessionResume => "resuming the harness session",
            Self::RunnerStartSessionLoad => "loading the harness session",
            Self::RunnerStartSessionNotFound => "finding the saved harness session",
            Self::RunnerStartSignInRequired => "signing in to the harness",
            Self::RunnerStartActivationCommit => "recording the started session",
            Self::RunnerStartReadyHandoff => "handing the ready session over",
            Self::RunnerStartTimeout => "waiting for the harness to start",
            Self::RunnerStartUnexpected => "starting the harness",
        }
    }
}
