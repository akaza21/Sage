//! Where a Pi runtime's process comes from. The runtime carries its launch
//! authority itself, as every other binding's runtime does, so the app holds
//! `PiRuntime` directly and every `HarnessAdapter` method it implements is
//! the one the app calls: no wrapper can leave one out.

use crate::acp::{
    bindings::{adapter::AdapterRuntimeError, runtime::LaunchableRuntime},
    core::host::ActivationMode,
    process::LaunchSpec,
};
use sage_acp_protocol::contract::RuntimeEpoch;

use super::PiRuntime;

pub(crate) trait PiLaunch: Send {
    fn harness_version(&self) -> Option<&str> {
        None
    }
    fn bind_launch_model(&mut self, _model: Option<&str>) {}
    /// A launch is used at most once.
    fn launch_spec(&mut self, epoch: RuntimeEpoch) -> Result<LaunchSpec, AdapterRuntimeError>;
    fn revalidate_title(&self) -> Result<(), AdapterRuntimeError> {
        Err(AdapterRuntimeError::LaunchUnavailable)
    }
}

impl PiRuntime {
    pub(crate) fn with_launch(mut self, launch: impl PiLaunch + 'static) -> Self {
        self.launch = Some(Box::new(launch));
        self
    }
}

impl LaunchableRuntime for PiRuntime {
    fn bind_activation(&mut self, mode: &ActivationMode) {
        let model = match mode {
            ActivationMode::New { model, .. } => model.as_ref().map(|id| id.as_str()),
            _ => None,
        };
        if let Some(launch) = self.launch.as_mut() {
            launch.bind_launch_model(model);
        }
    }

    fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        let epoch = self.runtime_epoch;
        let spec = self
            .launch
            .as_mut()
            .ok_or(AdapterRuntimeError::LaunchUnavailable)?
            .launch_spec(epoch)?;
        self.title_launch = super::super::title_launch::TitleLaunch::capture(&spec);
        Ok(spec)
    }
}
