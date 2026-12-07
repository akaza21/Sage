use std::{ffi::OsString, path::PathBuf, time::Duration};

use sage_binding_acp::{
    AdmittedStandardAcpBinding,
    antigravity_probe::{binding_environment, invalidate_models_cache, profile_directory},
    auth_probe::{StandardAcpAuthError, probe_acp_auth_methods, run_acp_authenticate},
};
use sage_domain::harness::{OfferedAuthKind, OfferedAuthMethod};

use super::registry::{AuthProvider, BindingRegistry};

const PROBE_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const AGENT_AUTH_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSignInLaunch {
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandardAcpAuthOutcome {
    Authenticated,
    TerminalLaunch(TerminalSignInLaunch),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardAcpAuthFailure {
    BindingUnavailable,
    UnsupportedHarness,
    MethodNotOffered,
    EnvVarMethod,
    OtherMethod,
    ProfileUnavailable,
    Timeout,
    Protocol,
    Rejected,
}

pub fn execute_authenticate(
    registry: &BindingRegistry,
    binding_id: &str,
    method_id: &str,
) -> Result<StandardAcpAuthOutcome, StandardAcpAuthFailure> {
    let record = registry
        .route(binding_id)
        .map_err(|_| StandardAcpAuthFailure::BindingUnavailable)?;
    if !matches!(record.auth_provider, AuthProvider::StandardAcp) {
        return Err(StandardAcpAuthFailure::UnsupportedHarness);
    }
    let admitted = record
        .admit()
        .map_err(|_| StandardAcpAuthFailure::BindingUnavailable)?;
    let binding = admitted
        .standard_acp_binding()
        .ok_or(StandardAcpAuthFailure::BindingUnavailable)?;

    let (_, mut offered) = record.recorded_sign_in();
    if offered.is_empty() {
        offered = probe_acp_auth_methods(binding, PROBE_AUTH_TIMEOUT).map_err(map_auth_error)?;
    }
    let method = offered
        .into_iter()
        .find(|entry| entry.id == method_id)
        .ok_or(StandardAcpAuthFailure::MethodNotOffered)?;

    match method.kind {
        OfferedAuthKind::Agent => {
            run_acp_authenticate(binding, &method.id, AGENT_AUTH_TIMEOUT)
                .map_err(map_auth_error)?;
            record.clear_recorded_sign_in();
            invalidate_models_cache(binding.binding_digest());
            Ok(StandardAcpAuthOutcome::Authenticated)
        }
        OfferedAuthKind::Terminal => {
            prepare_terminal_launch(binding, &method).map(StandardAcpAuthOutcome::TerminalLaunch)
        }
        OfferedAuthKind::EnvVar => Err(StandardAcpAuthFailure::EnvVarMethod),
        OfferedAuthKind::Other => Err(StandardAcpAuthFailure::OtherMethod),
    }
}

fn prepare_terminal_launch(
    binding: &AdmittedStandardAcpBinding,
    method: &OfferedAuthMethod,
) -> Result<TerminalSignInLaunch, StandardAcpAuthFailure> {
    binding
        .revalidate()
        .map_err(|_| StandardAcpAuthFailure::BindingUnavailable)?;
    let environment =
        binding_environment(binding).ok_or(StandardAcpAuthFailure::BindingUnavailable)?;
    let cwd = profile_directory(&environment).ok_or(StandardAcpAuthFailure::ProfileUnavailable)?;
    let args = terminal_args(binding, method);
    Ok(TerminalSignInLaunch {
        executable: binding.candidate().runtime.path.clone(),
        args,
        environment,
        cwd,
    })
}

fn terminal_args(
    binding: &AdmittedStandardAcpBinding,
    method: &OfferedAuthMethod,
) -> Vec<OsString> {
    let fixed = binding.profile().fixed_args;
    let mut args = Vec::new();
    let repeats_fixed = !fixed.is_empty()
        && method.terminal_args.len() >= fixed.len()
        && method
            .terminal_args
            .iter()
            .zip(fixed.iter())
            .all(|(left, right)| left == right);
    if !repeats_fixed {
        args.extend(fixed.iter().map(OsString::from));
    }
    args.extend(binding.extension().args.iter().map(OsString::from));
    args.extend(method.terminal_args.iter().map(OsString::from));
    args
}

#[cfg(any(test, feature = "test-support"))]
pub fn terminal_args_for_test(
    binding: &AdmittedStandardAcpBinding,
    method: &OfferedAuthMethod,
) -> Vec<OsString> {
    terminal_args(binding, method)
}

fn map_auth_error(error: StandardAcpAuthError) -> StandardAcpAuthFailure {
    match error {
        StandardAcpAuthError::LaunchUnavailable => StandardAcpAuthFailure::BindingUnavailable,
        StandardAcpAuthError::Timeout => StandardAcpAuthFailure::Timeout,
        StandardAcpAuthError::Protocol => StandardAcpAuthFailure::Protocol,
        StandardAcpAuthError::Rejected => StandardAcpAuthFailure::Rejected,
    }
}
