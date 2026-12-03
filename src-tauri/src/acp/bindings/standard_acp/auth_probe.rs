//! Short-lived contained Standard ACP `initialize` and `authenticate`
//! handshakes shared by generic Standard ACP sign-in commands.

use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use sage_domain::harness::OfferedAuthMethod;

use super::{
    AdmittedStandardAcpBinding, StandardAcpHandshake,
    antigravity_probe::{binding_environment, profile_directory, spawn_contained},
    runtime::auth::parse_auth_methods,
};

const AUTH_STDOUT_BYTES_MAX: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandardAcpAuthError {
    LaunchUnavailable,
    Timeout,
    Protocol,
    Rejected,
}

/// Runs a short-lived contained Standard ACP `initialize` handshake to read
/// the agent's advertised `authMethods`.
pub(crate) fn probe_acp_auth_methods(
    binding: &AdmittedStandardAcpBinding,
    timeout: Duration,
) -> Result<Vec<OfferedAuthMethod>, StandardAcpAuthError> {
    run_acp_auth_session(binding, None, timeout).map(|methods| methods.unwrap_or_default())
}

/// Runs a short-lived contained Standard ACP `initialize` -> `authenticate`
/// handshake for an `AuthKind::Agent` method.
pub(crate) fn run_acp_authenticate(
    binding: &AdmittedStandardAcpBinding,
    method_id: &str,
    timeout: Duration,
) -> Result<(), StandardAcpAuthError> {
    run_acp_auth_session(binding, Some(method_id), timeout).map(|_| ())
}

fn run_acp_auth_session(
    binding: &AdmittedStandardAcpBinding,
    method_id: Option<&str>,
    timeout: Duration,
) -> Result<Option<Vec<OfferedAuthMethod>>, StandardAcpAuthError> {
    binding
        .revalidate()
        .map_err(|_| StandardAcpAuthError::LaunchUnavailable)?;
    let environment =
        binding_environment(binding).ok_or(StandardAcpAuthError::LaunchUnavailable)?;
    let cwd = profile_directory(&environment).ok_or(StandardAcpAuthError::LaunchUnavailable)?;
    let mut args: Vec<OsString> = Vec::new();
    if let Some(entrypoint) = &binding.candidate().entrypoint {
        args.push(OsString::from(&entrypoint.path));
    }
    args.extend(binding.profile().fixed_args.iter().map(OsString::from));
    args.extend(binding.extension().args.iter().map(OsString::from));
    let mut handshake = StandardAcpHandshake::new(binding.profile());
    let init_request = handshake
        .initialize()
        .map_err(|_| StandardAcpAuthError::Protocol)?;

    let mut spawned = spawn_contained(
        &binding.candidate().runtime.path,
        &args,
        &environment,
        &cwd,
        true,
        false,
    )
    .ok_or(StandardAcpAuthError::LaunchUnavailable)?;
    let mut stdin = spawned
        .child
        .stdin
        .take()
        .ok_or(StandardAcpAuthError::Protocol)?;
    let stdout = spawned
        .child
        .stdout
        .take()
        .ok_or(StandardAcpAuthError::Protocol)?;
    let (tx, rx) = mpsc::sync_channel::<Value>(8);
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout.take(AUTH_STDOUT_BYTES_MAX))
            .lines()
            .map_while(Result::ok)
        {
            if let Ok(value) = serde_json::from_str::<Value>(&line)
                && value.get("id").is_some()
                && tx.send(value).is_err()
            {
                break;
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let outcome = (|| -> Result<Option<Vec<OfferedAuthMethod>>, StandardAcpAuthError> {
        writeln!(stdin, "{init_request}")
            .and_then(|()| stdin.flush())
            .map_err(|_| StandardAcpAuthError::Protocol)?;
        let init_reply = recv_response_id(&rx, 1, deadline)?;
        handshake
            .accept_initialize(&init_reply)
            .map_err(|_| StandardAcpAuthError::Protocol)?;
        let methods = parse_auth_methods(&init_reply);
        let Some(method_id) = method_id else {
            return Ok(Some(methods));
        };
        let auth_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "authenticate",
            "params": { "methodId": method_id }
        });
        writeln!(stdin, "{auth_req}")
            .and_then(|()| stdin.flush())
            .map_err(|_| StandardAcpAuthError::Protocol)?;
        let auth_reply = recv_response_id(&rx, 2, deadline)?;
        if auth_reply.get("error").is_some() {
            return Err(StandardAcpAuthError::Rejected);
        }
        if !auth_reply.get("result").is_some_and(Value::is_object) {
            return Err(StandardAcpAuthError::Protocol);
        }
        Ok(None)
    })();

    drop(stdin);
    drop(rx);
    drop(spawned);
    let _ = reader.join();
    outcome
}

fn recv_response_id(
    rx: &mpsc::Receiver<Value>,
    expected_id: u64,
    deadline: Instant,
) -> Result<Value, StandardAcpAuthError> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(StandardAcpAuthError::Timeout);
        }
        let value = rx.recv_timeout(remaining).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => StandardAcpAuthError::Timeout,
            mpsc::RecvTimeoutError::Disconnected => StandardAcpAuthError::Protocol,
        })?;
        if value.get("id").and_then(Value::as_u64) == Some(expected_id) {
            return Ok(value);
        }
    }
}
