//! Generic ACP `authenticate_acp_harness` Tauri command for Standard ACP
//! bindings (Antigravity, OpenCode, Custom ACP). Dispatches strictly on the
//! agent's advertised `authMethods` (`AuthKind::Agent` vs `AuthKind::Terminal`).

use std::{ffi::OsString, path::Path, time::Duration};

use serde::{Deserialize, Serialize};
use tauri::State;

use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::BindingId,
};
use sage_domain::harness::{OfferedAuthKind, OfferedAuthMethod};

use crate::{
    acp::{
        bindings::{
            registry::AuthProvider,
            standard_acp::{
                AdmittedStandardAcpBinding,
                antigravity_probe::{
                    binding_environment, invalidate_models_cache, profile_directory,
                },
                auth_probe::{StandardAcpAuthError, probe_acp_auth_methods, run_acp_authenticate},
            },
        },
        ipc::{AcpIpcError, AcpUnavailableReason},
    },
    state::AppState,
};

use super::errors::{binding_unavailable, safe_message};

const PROBE_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const AGENT_AUTH_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuthenticateAcpHarnessRequest {
    pub binding_id: BindingId,
    pub method_id: RequiredText<64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StandardAuthStatus {
    Authenticated,
    TerminalLaunched,
    TerminalRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateAcpHarnessResponse {
    pub status: StandardAuthStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<SafeText<512>>,
}

#[tauri::command]
pub async fn authenticate_acp_harness(
    state: State<'_, AppState>,
    request: AuthenticateAcpHarnessRequest,
) -> Result<AuthenticateAcpHarnessResponse, AcpIpcError> {
    authenticate_acp_harness_inner(&state, request).await
}

pub(crate) async fn authenticate_acp_harness_inner(
    state: &AppState,
    request: AuthenticateAcpHarnessRequest,
) -> Result<AuthenticateAcpHarnessResponse, AcpIpcError> {
    let registry = std::sync::Arc::clone(state.harnesses.binding_registry());
    let binding_id = request.binding_id.as_str().to_owned();
    let method_id = request.method_id.as_str().to_owned();
    tokio::task::spawn_blocking(move || execute_authenticate(&registry, &binding_id, &method_id))
        .await
        .map_err(|_| AcpIpcError::Internal {
            message: safe_message("Authentication task terminated unexpectedly."),
        })?
}

fn execute_authenticate(
    registry: &crate::acp::bindings::registry::BindingRegistry,
    binding_id: &str,
    method_id: &str,
) -> Result<AuthenticateAcpHarnessResponse, AcpIpcError> {
    let record = registry
        .route(binding_id)
        .map_err(|_| binding_unavailable())?;
    if !matches!(record.auth_provider, AuthProvider::StandardAcp) {
        return Err(AcpIpcError::Unavailable {
            reason: AcpUnavailableReason::CapabilityUnavailable,
            message: safe_message("This harness does not support Standard ACP authentication."),
        });
    }
    let admitted = record.admit().map_err(|_| binding_unavailable())?;
    let binding = admitted
        .standard_acp_binding()
        .ok_or_else(binding_unavailable)?;

    let (_, mut offered) = record.recorded_sign_in();
    if offered.is_empty() {
        offered = probe_acp_auth_methods(binding, PROBE_AUTH_TIMEOUT).map_err(map_auth_error)?;
    }
    let method = offered
        .into_iter()
        .find(|entry| entry.id == method_id)
        .ok_or_else(|| AcpIpcError::InvalidRequest {
            message: safe_message(
                "The requested authentication method is not offered by this harness.",
            ),
        })?;

    match method.kind {
        OfferedAuthKind::Agent => {
            run_acp_authenticate(binding, &method.id, AGENT_AUTH_TIMEOUT)
                .map_err(map_auth_error)?;
            record.clear_recorded_sign_in();
            invalidate_models_cache(binding.binding_digest());
            Ok(AuthenticateAcpHarnessResponse {
                status: StandardAuthStatus::Authenticated,
                message: None,
            })
        }
        OfferedAuthKind::Terminal => launch_terminal_method(binding, &method),
        OfferedAuthKind::EnvVar => Err(AcpIpcError::InvalidRequest {
            message: safe_message(
                "Configure the required environment variable outside Sage, then try again.",
            ),
        }),
        OfferedAuthKind::Other => Err(AcpIpcError::InvalidRequest {
            message: safe_message("Complete sign-in outside Sage, then try again."),
        }),
    }
}

fn terminal_args(
    binding: &AdmittedStandardAcpBinding,
    method: &OfferedAuthMethod,
) -> Vec<OsString> {
    let fixed = binding.profile().fixed_args;
    let mut args = Vec::new();
    if let Some(entrypoint) = &binding.candidate().entrypoint {
        args.push(OsString::from(&entrypoint.path));
    }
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

fn launch_terminal_method(
    binding: &AdmittedStandardAcpBinding,
    method: &OfferedAuthMethod,
) -> Result<AuthenticateAcpHarnessResponse, AcpIpcError> {
    binding.revalidate().map_err(|_| binding_unavailable())?;
    let environment = binding_environment(binding).ok_or_else(binding_unavailable)?;
    let cwd = profile_directory(&environment).ok_or_else(|| AcpIpcError::Unavailable {
        reason: AcpUnavailableReason::CapabilityUnavailable,
        message: safe_message("User profile directory is unavailable for terminal sign-in."),
    })?;
    let args = terminal_args(binding, method);
    launch_terminal_console(&binding.candidate().runtime.path, &args, &environment, &cwd)
}

#[cfg(windows)]
fn launch_terminal_console(
    path: &Path,
    args: &[OsString],
    environment: &[(OsString, OsString)],
    cwd: &Path,
) -> Result<AuthenticateAcpHarnessResponse, AcpIpcError> {
    use std::{mem::size_of, ptr::null};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, PROCESS_INFORMATION,
            STARTUPINFOW,
        },
    };
    let application =
        crate::acp::process::windows_wide_z(path.as_os_str()).map_err(|_| terminal_failed())?;
    let mut command_line =
        crate::acp::process::windows_command_line(path, args).map_err(|_| terminal_failed())?;
    let env_block = crate::acp::process::windows_environment_block(environment)
        .map_err(|_| terminal_failed())?;
    let cwd_wide =
        crate::acp::process::windows_wide_z(cwd.as_os_str()).map_err(|_| terminal_failed())?;
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).map_err(|_| terminal_failed())?,
        ..STARTUPINFOW::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: `application`, `command_line`, `env_block`, and `cwd_wide` are
    // NUL-terminated UTF-16 buffers valid for the duration of `CreateProcessW`,
    // `command_line` is mutable as required by Win32, and `startup`/`process`
    // are properly initialized structs.
    if unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT,
            env_block.as_ptr().cast(),
            cwd_wide.as_ptr(),
            &startup,
            &mut process,
        )
    } == 0
    {
        return Err(terminal_failed());
    }
    // SAFETY: `CreateProcessW` succeeded and returned valid thread and process
    // handles owned by this caller; closing them detaches our handle references
    // without terminating the launched console.
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(AuthenticateAcpHarnessResponse {
        status: StandardAuthStatus::TerminalLaunched,
        message: None,
    })
}

#[cfg(not(windows))]
fn launch_terminal_console(
    path: &Path,
    args: &[OsString],
    _environment: &[(OsString, OsString)],
    _cwd: &Path,
) -> Result<AuthenticateAcpHarnessResponse, AcpIpcError> {
    let basename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("agent");
    let joined_args = args
        .iter()
        .filter_map(|arg| arg.to_str())
        .collect::<Vec<_>>()
        .join(" ");
    let hint = if joined_args.is_empty() {
        format!("Run {basename} in a terminal to complete sign-in.")
    } else {
        format!("Run {basename} {joined_args} in a terminal to complete sign-in.")
    };
    Ok(AuthenticateAcpHarnessResponse {
        status: StandardAuthStatus::TerminalRequired,
        message: SafeText::new("authMessage", hint).ok(),
    })
}

#[cfg(windows)]
fn terminal_failed() -> AcpIpcError {
    AcpIpcError::Internal {
        message: safe_message("Could not launch terminal sign-in."),
    }
}

fn map_auth_error(error: StandardAcpAuthError) -> AcpIpcError {
    match error {
        StandardAcpAuthError::LaunchUnavailable => binding_unavailable(),
        StandardAcpAuthError::Timeout => AcpIpcError::Unavailable {
            reason: AcpUnavailableReason::CapabilityUnavailable,
            message: safe_message("Authentication timed out before the harness replied."),
        },
        StandardAcpAuthError::Protocol => AcpIpcError::Internal {
            message: safe_message("The harness returned an invalid authentication response."),
        },
        StandardAcpAuthError::Rejected => AcpIpcError::SignInRequired {
            message: safe_message("Authentication was rejected or cancelled."),
            terminal_at: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::bindings::{
        codex::CodexBindingRegistration,
        registry::BindingRegistry,
        standard_acp::{
            ANTIGRAVITY_BINDING_ID, AntigravityBindingRegistration, StandardAcpBindingSource,
            custom_executable::write_test_executable,
        },
    };

    #[test]
    fn terminal_args_combine_fixed_args_once_with_method_args() {
        let dir = sage_test_support::test_paths::temp_dir()
            .join(format!("sage-std-auth-args-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        write_test_executable(&exe, b"synthetic-agy");
        let reg = AntigravityBindingRegistration::admitted_for_test(&exe, "1.5.19");
        let binding = reg.admitted().unwrap();
        let method = OfferedAuthMethod {
            id: "terminal-login".into(),
            name: "Terminal Login".into(),
            description: None,
            kind: OfferedAuthKind::Terminal,
            terminal_args: vec!["--login".into()],
            env_var: None,
        };
        assert_eq!(
            terminal_args(&binding, &method),
            vec![OsString::from("acp"), OsString::from("--login")]
        );
        let already_prefixed = OfferedAuthMethod {
            terminal_args: vec!["acp".into(), "--login".into()],
            ..method
        };
        assert_eq!(
            terminal_args(&binding, &already_prefixed),
            vec![OsString::from("acp"), OsString::from("--login")]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_unknown_binding_and_unoffered_or_env_var_methods() {
        let dir = sage_test_support::test_paths::temp_dir()
            .join(format!("sage-std-auth-reject-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        write_test_executable(&exe, b"synthetic-agy");
        let reg = AntigravityBindingRegistration::admitted_for_test(&exe, "1.5.19");
        reg.record_sign_in_methods(vec![OfferedAuthMethod {
            id: "env-key".into(),
            name: "API Key".into(),
            description: None,
            kind: OfferedAuthKind::EnvVar,
            terminal_args: Vec::new(),
            env_var: Some("GEMINI_API_KEY".into()),
        }]);
        let registry = BindingRegistry::new_with_antigravity_for_test(
            CodexBindingRegistration::unavailable_for_test(),
            reg,
        );
        assert!(matches!(
            execute_authenticate(&registry, "unknown-binding", "oauth-personal"),
            Err(AcpIpcError::Unavailable {
                reason: AcpUnavailableReason::BindingUnavailable,
                ..
            })
        ));
        assert!(matches!(
            execute_authenticate(&registry, ANTIGRAVITY_BINDING_ID, "not-offered"),
            Err(AcpIpcError::InvalidRequest { .. })
        ));
        assert!(matches!(
            execute_authenticate(&registry, ANTIGRAVITY_BINDING_ID, "env-key"),
            Err(AcpIpcError::InvalidRequest { .. })
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
