use sage_acp_core::{
    ActivationMode, AdapterRuntimeError, LaunchSpec, LaunchableRuntime, OrAdapterError,
};
use sage_acp_protocol::{
    contract::RuntimeEpoch,
    session_config::{ConfigMutation, ConfigValue},
};

use super::PiRuntime;

pub(crate) trait PiLaunch: Send {
    fn harness_version(&self) -> Option<&str> {
        None
    }
    fn bind_launch_model(&mut self, _model: Option<&str>) {}
    fn bind_launch_thinking(&mut self, _thinking: Option<&str>) {}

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
            ActivationMode::New { model, .. } => model.as_ref(),
            _ => None,
        };
        if let Some(launch) = self.launch.as_mut() {
            launch.bind_launch_model(model.map(|id| id.as_str()));
        }
    }

    fn bind_launch_choices(&mut self, choices: &[ConfigMutation]) {
        let thinking = choices.iter().rev().find_map(|choice| match choice {
            ConfigMutation::Option {
                config_id,
                value: ConfigValue::Select { value },
            } if config_id.as_str() == super::support::THINKING
                && crate::translator::valid_thinking_level(value.as_str()) =>
            {
                Some(value.as_str())
            }
            _ => None,
        });
        if let Some(launch) = self.launch.as_mut() {
            launch.bind_launch_thinking(thinking);
        }
    }

    fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        let epoch = self.runtime_epoch;
        let spec = self
            .launch
            .as_mut()
            .or_launch_unavailable()?
            .launch_spec(epoch)?;
        self.title_launch = super::super::title_launch::TitleLaunch::capture(&spec);
        Ok(spec)
    }
}
