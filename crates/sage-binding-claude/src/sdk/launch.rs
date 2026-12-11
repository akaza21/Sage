use std::{ffi::OsString, path::Path};

use super::{
    admission::SDK_ARGS,
    fork::{Fork, ForkCopy},
    transcript,
};
use sage_acp_core::{ActivationMode, AdapterRuntimeError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionLaunch {
    pub(crate) session_id: String,
    pub(crate) resume: bool,
    pub(crate) model: Option<String>,
    pub(crate) rewind_at: Option<String>,
}

impl SessionLaunch {
    pub(super) fn from_mode(mode: &ActivationMode) -> Option<Self> {
        let (session_id, resume, model, rewind_at) = match mode {
            ActivationMode::New { model, .. } => {
                (uuid::Uuid::new_v4().to_string(), false, model, None)
            }
            ActivationMode::Resume {
                external_session_id,
                model,
                rewind_at,
                ..
            } => (
                external_session_id.as_str().to_owned(),
                true,
                model,
                rewind_at.clone(),
            ),
            ActivationMode::Load { .. } => return None,
        };
        Some(Self {
            session_id,
            resume,
            model: model.as_ref().map(|model| model.as_str().to_owned()),
            rewind_at,
        })
    }

    pub(super) fn args(&self, config: Option<&Path>) -> Result<Vec<OsString>, AdapterRuntimeError> {
        let mut args: Vec<OsString> = SDK_ARGS.iter().map(OsString::from).collect();
        args.extend(self.session_args(config)?);
        Ok(args)
    }

    pub(super) fn session_args(
        &self,
        config: Option<&Path>,
    ) -> Result<Vec<OsString>, AdapterRuntimeError> {
        let mut args: Vec<OsString> = if self.resume {
            self.resume_args(config)?
        } else {
            vec!["--session-id".into(), self.session_id.clone().into()]
        };
        if let Some(model) = self.model.as_deref().filter(|model| *model != "default") {
            args.extend(["--model".into(), model.into()]);
        }
        Ok(args)
    }

    fn resume_args(&self, config: Option<&Path>) -> Result<Vec<OsString>, AdapterRuntimeError> {
        let fork = Fork::parse(&self.session_id);
        let (session, written) = match (&fork, config) {
            (Some(fork), Some(config)) => match fork.copy(config) {
                ForkCopy::Pending if self.rewind_at.is_none() => return Ok(fork.copy_args()),
                ForkCopy::Pending => return Err(AdapterRuntimeError::RewindUnavailable),
                ForkCopy::Written(path) => (fork.session.as_str(), Some(path)),
                ForkCopy::Unknown => (fork.session.as_str(), None),
            },
            (Some(fork), None) => (fork.session.as_str(), None),
            (None, _) => (self.session_id.as_str(), None),
        };
        let mut args: Vec<OsString> = vec!["--resume".into(), session.into()];
        let Some(at) = &self.rewind_at else {
            return Ok(args);
        };
        let path = written.or_else(|| {
            fork.is_none()
                .then_some(config)
                .flatten()
                .and_then(|config| transcript::transcript(config, session))
        });
        let path = path.ok_or(AdapterRuntimeError::RewindUnavailable)?;
        transcript::validate_cut(&path, at).map_err(|_| AdapterRuntimeError::RewindUnavailable)?;
        args.extend(["--resume-session-at".into(), at.into()]);
        Ok(args)
    }
}
