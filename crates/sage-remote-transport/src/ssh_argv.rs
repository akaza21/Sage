//! Safe OpenSSH argv construction and target validation (never shell-interpolated).

use std::ffi::OsString;
use std::path::Path;

use sage_host_protocol::route::{RouteError, SshTarget};

use crate::TransportError;

pub const DEFAULT_SSH_CONNECT_TIMEOUT_SECS: u16 = 15;
pub const SSO_SSH_CONNECT_TIMEOUT_SECS: u16 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlMasterOptions {
    pub connect_timeout_secs: u16,
    pub use_askpass: bool,
}

impl Default for ControlMasterOptions {
    fn default() -> Self {
        Self {
            connect_timeout_secs: DEFAULT_SSH_CONNECT_TIMEOUT_SECS,
            use_askpass: false,
        }
    }
}

impl ControlMasterOptions {
    pub const fn sso(use_askpass: bool) -> Self {
        Self {
            connect_timeout_secs: SSO_SSH_CONNECT_TIMEOUT_SECS,
            use_askpass,
        }
    }

    pub const fn batch_only(self) -> Self {
        Self {
            connect_timeout_secs: self.connect_timeout_secs,
            use_askpass: false,
        }
    }
}

pub const fn supports_control_master() -> bool {
    !cfg!(windows)
}

pub fn validate_ssh_target(target: &SshTarget) -> Result<(), RouteError> {
    target.validate()?;
    if target.host.contains('@') || target.host.contains('\0') {
        return Err(RouteError::InvalidHost);
    }
    if let Some(user) = &target.user
        && (user.contains('@') || user.contains('\0'))
    {
        return Err(RouteError::InvalidUser);
    }
    if let Some(identity) = &target.identity_file
        && identity.chars().any(is_forbidden_identity_char)
    {
        return Err(RouteError::InvalidIdentityFile);
    }
    if let Some(jump) = &target.proxy_jump
        && jump.contains('\0')
    {
        return Err(RouteError::InvalidProxyJump);
    }
    Ok(())
}

fn is_forbidden_identity_char(c: char) -> bool {
    c == '\0'
        || c.is_control()
        || matches!(
            c,
            ';' | '&' | '|' | '$' | '`' | '(' | ')' | '<' | '>' | '*' | '?' | '\'' | '"'
        )
}

pub fn format_destination(target: &SshTarget) -> Result<String, RouteError> {
    validate_ssh_target(target)?;
    Ok(match &target.user {
        Some(user) => format!("{user}@{}", target.host),
        None => target.host.clone(),
    })
}

pub fn build_control_master_args(
    target: &SshTarget,
    control_path: &Path,
    options: ControlMasterOptions,
) -> Result<Vec<OsString>, TransportError> {
    let dest = format_destination(target)?;
    let mut args = base_ssh_options(options, true, true);
    args.push("-o".into());
    args.push("ControlMaster=auto".into());
    args.push("-o".into());
    args.push("ControlPersist=60".into());
    args.push("-o".into());
    args.push(opt_kv("ControlPath", &control_path.to_string_lossy()));
    push_target_flags(&mut args, target);
    args.push("-N".into());
    args.push("--".into());
    args.push(dest.into());
    Ok(args)
}

/// Builds direct `ssh` arguments preserving the user's SSH config (`ProxyJump` /
/// `ProxyCommand`), without `ControlMaster`, `ControlPath`, `-F none`, or `RemoteCommand=none`.
pub fn build_direct_ssh_args(
    target: &SshTarget,
    options: ControlMasterOptions,
    remote_args: &[&str],
) -> Result<Vec<OsString>, TransportError> {
    let dest = format_destination(target)?;
    let mut args = base_ssh_options(options, false, true);
    push_target_flags(&mut args, target);
    args.push("--".into());
    args.push(dest.into());
    for arg in remote_args {
        args.push((*arg).into());
    }
    Ok(args)
}

/// Builds direct `ssh` arguments for child spawns, forcing `BatchMode=yes` unless an
/// active askpass environment is attached to that child `Command`.
pub fn build_direct_child_ssh_args(
    target: &SshTarget,
    options: ControlMasterOptions,
    has_askpass_env: bool,
    remote_args: &[&str],
) -> Result<Vec<OsString>, TransportError> {
    let effective = if has_askpass_env {
        options
    } else {
        options.batch_only()
    };
    build_direct_ssh_args(target, effective, remote_args)
}

/// Builds direct `ssh -N -L` arguments for platforms without `ControlMaster` (Windows).
pub fn build_direct_port_forward_args(
    target: &SshTarget,
    options: ControlMasterOptions,
    local_port: u16,
    remote_port: u16,
) -> Result<Vec<OsString>, TransportError> {
    if local_port == 0 || remote_port == 0 {
        return Err(RouteError::InvalidPort.into());
    }
    let dest = format_destination(target)?;
    let mut args = base_ssh_options(options, true, false);
    args.push("-o".into());
    args.push("ExitOnForwardFailure=yes".into());
    push_target_flags(&mut args, target);
    args.push("-N".into());
    args.push("-L".into());
    args.push(format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}").into());
    args.push("--".into());
    args.push(dest.into());
    Ok(args)
}

/// Builds direct `ssh -N -L` arguments, forcing `BatchMode=yes` unless an active
/// askpass environment is attached to that child `Command`.
pub fn build_direct_port_forward_args_checked(
    target: &SshTarget,
    options: ControlMasterOptions,
    has_askpass_env: bool,
    local_port: u16,
    remote_port: u16,
) -> Result<Vec<OsString>, TransportError> {
    let effective = if has_askpass_env {
        options
    } else {
        options.batch_only()
    };
    build_direct_port_forward_args(target, effective, local_port, remote_port)
}

fn base_ssh_options(
    options: ControlMasterOptions,
    no_remote_command: bool,
    clear_forwardings: bool,
) -> Vec<OsString> {
    let timeout = options.connect_timeout_secs.clamp(5, 300);
    let batch_mode = if options.use_askpass { "no" } else { "yes" };
    let mut args: Vec<OsString> = vec![
        "-o".into(),
        format!("BatchMode={batch_mode}").into(),
        "-o".into(),
        "StrictHostKeyChecking=accept-new".into(),
    ];
    if no_remote_command {
        args.push("-o".into());
        args.push("RemoteCommand=none".into());
    }
    args.extend([
        "-o".into(),
        "RequestTTY=no".into(),
        "-o".into(),
        format!("ConnectTimeout={timeout}").into(),
    ]);
    if clear_forwardings {
        args.push("-o".into());
        args.push("ClearAllForwardings=yes".into());
    }
    args.extend([
        "-o".into(),
        "PermitLocalCommand=no".into(),
        "-o".into(),
        "ServerAliveInterval=15".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
    ]);
    args
}

fn push_target_flags(args: &mut Vec<OsString>, target: &SshTarget) {
    if let Some(port) = target.port {
        args.push("-p".into());
        args.push(port.to_string().into());
    }
    if let Some(identity) = &target.identity_file {
        args.push("-i".into());
        args.push(identity.into());
        args.push("-o".into());
        args.push("IdentitiesOnly=yes".into());
    }
    if let Some(jump) = &target.proxy_jump {
        args.push("-J".into());
        args.push(jump.into());
    }
}

pub fn build_control_child_args(
    target: &SshTarget,
    control_path: &Path,
    remote_args: &[&str],
) -> Result<Vec<OsString>, TransportError> {
    let dest = format_destination(target)?;
    let mut args: Vec<OsString> = vec![
        "-F".into(),
        "none".into(),
        "-o".into(),
        opt_kv("ControlPath", &control_path.to_string_lossy()),
        "-o".into(),
        "ProxyCommand=false".into(),
        "-o".into(),
        "ClearAllForwardings=yes".into(),
        "-o".into(),
        "PermitLocalCommand=no".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "--".into(),
        dest.into(),
    ];
    for arg in remote_args {
        args.push((*arg).into());
    }
    Ok(args)
}

pub fn build_port_forward_args(
    target: &SshTarget,
    control_path: &Path,
    cancel: bool,
    local_port: u16,
    remote_port: u16,
) -> Result<Vec<OsString>, TransportError> {
    if local_port == 0 || remote_port == 0 {
        return Err(RouteError::InvalidPort.into());
    }
    let dest = format_destination(target)?;
    Ok(vec![
        "-F".into(),
        "none".into(),
        "-o".into(),
        opt_kv("ControlPath", &control_path.to_string_lossy()),
        "-o".into(),
        "ProxyCommand=false".into(),
        "-O".into(),
        if cancel { "cancel" } else { "forward" }.into(),
        "-L".into(),
        format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}").into(),
        "--".into(),
        dest.into(),
    ])
}

fn opt_kv(key: &str, value: &str) -> OsString {
    format!("{key}={value}").into()
}
