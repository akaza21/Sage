//! Remote `sage-host` probe-first bootstrap and SHA-256 tamper-verified install.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::id::{RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{BootstrapStage, HostConnectError};

use crate::TransportError;
use crate::bootstrap_checks::remote_download_install_script_checked;
pub use crate::bootstrap_checks::{
    MAX_HOST_BINARY_BYTES, arch_slug, host_version_line, os_slug, remote_stdin_install_script,
    sha256_hex, validate_sha256_hex, validate_version_token, verify_sha256,
};
use crate::bootstrap_windows::{reported_error, windows_install_script, windows_probe_script};
use crate::helper_cache::{HelperCache, RemoteHelperKey, VerifiedRemoteHelper};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseChecksum {
    pub target: &'static str,
    pub sha256_hex: &'static str,
    pub download_url: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteProbeResult {
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub in_the_way: Option<HelperInTheWay>,
    pub installed_version_matches: bool,
    pub installed_sha256: String,
    pub binary_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrappedBinary {
    pub remote_path: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub used_existing: bool,
}

pub struct LocalHelper {
    pub path: PathBuf,
    pub sha256_hex: String,
}

impl LocalHelper {
    async fn read(self) -> Result<Vec<u8>, TransportError> {
        tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(&self.path)?;
            verify_sha256(&bytes, &self.sha256_hex)?;
            Ok(bytes)
        })
        .await
        .map_err(|_| TransportError::Closed)?
    }
}

pub type RemoteExecFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, TransportError>> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteShell {
    Posix,
    PowerShell,
}

pub trait RemoteBootstrapExecutor: Send + Sync {
    fn exec_script<'a>(
        &'a self,
        shell: RemoteShell,
        script: &'a str,
    ) -> RemoteExecFuture<'a, String>;
    fn upload_and_install<'a>(
        &'a self,
        shell: RemoteShell,
        script: &'a str,
        payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()>;
}

pub fn remote_probe_script(version: &str) -> Result<String, TransportError> {
    validate_version_token(version)?;
    Ok(format!(
        "uname -s; uname -m; \
         BIN=\"$HOME/.sage/bin/sage-host-{version}\"; \
         echo \"BIN=$BIN\"; \
         if [ -x \"$BIN\" ]; then \
           VER=$(\"$BIN\" --version 2>/dev/null || true); \
           echo \"VER=$VER\"; \
           echo \"SUM=$( (sha256sum \"$BIN\" || shasum -a 256 \"$BIN\") 2>/dev/null | awk '{{print $1}}')\"; \
           \"$BIN\" --make-way </dev/null >/dev/null 2>&1; echo \"WAY=$?\"; \
         else \
           echo \"VER=\"; \
         fi"
    ))
}

pub fn parse_remote_probe(
    stdout: &str,
    expected_version: &str,
) -> Result<RemoteProbeResult, TransportError> {
    let checking_err = |detail| TransportError::Bootstrap {
        stage: BootstrapStage::CheckingBinary,
        detail,
    };
    let mut lines = stdout.trim_start().lines().map(str::trim);
    let os = match lines.next().unwrap_or("") {
        "Linux" => RemoteOsKind::Linux,
        "Darwin" => RemoteOsKind::MacOs,
        s if s.starts_with("MINGW")
            || s.starts_with("MSYS")
            || s.starts_with("CYGWIN")
            || s == "Windows_NT" =>
        {
            RemoteOsKind::Windows
        }
        other => return Err(checking_err(format!("unsupported remote OS: {other}"))),
    };
    let arch = match lines.next().unwrap_or("") {
        "x86_64" | "amd64" | "AMD64" => RemoteArch::X86_64,
        "aarch64" | "arm64" | "ARM64" => RemoteArch::Aarch64,
        other => return Err(checking_err(format!("unsupported remote arch: {other}"))),
    };
    let mut in_the_way = None;
    let mut binary_path = format!("$HOME/.sage/bin/sage-host-{expected_version}");
    let (mut found_version, mut installed_sha256) = (String::new(), String::new());
    for line in lines {
        if let Some(code) = line.strip_prefix("WAY=") {
            in_the_way = code.parse().ok().and_then(HelperInTheWay::from_exit_code);
        } else if let Some(b) = line.strip_prefix("BIN=") {
            binary_path = b.to_owned();
        } else if let Some(v) = line.strip_prefix("VER=") {
            found_version = v.to_owned();
        } else if let Some(sum) = line.strip_prefix("SUM=") {
            installed_sha256 = sum.to_owned();
        }
    }
    Ok(RemoteProbeResult {
        os,
        arch,
        in_the_way,
        installed_version_matches: found_version == host_version_line(expected_version),
        installed_sha256,
        binary_path,
    })
}

pub fn remote_download_install_script(
    version: &str,
    checksum: &ReleaseChecksum,
) -> Result<String, TransportError> {
    remote_download_install_script_checked(version, checksum.sha256_hex, checksum.download_url)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelperBootstrapReport {
    pub reused_cached_helper: bool,
    pub helper_check_ms: u64,
    pub helper_transfer_ms: u64,
    pub subprocess_count: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct CachedBootstrapTarget<'a> {
    pub version: &'a str,
    pub route_key: &'a str,
    pub expected_host_id: Option<sage_host_protocol::id::HostInstanceId>,
    pub local_sha256_hint: Option<&'a str>,
    pub checksum: Option<&'a ReleaseChecksum>,
}

/// Checks `cache` for a verified remote helper matching `(route_key, expected_host_id, version, local_sha256)`
/// before running an SSH probe or binary upload, strictly invalidating on any failure (`#1413`).
pub async fn ensure_remote_binary_cached<E, F>(
    executor: &E,
    target: CachedBootstrapTarget<'_>,
    cache: &HelperCache,
    resolve_local: F,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<BootstrappedBinary, TransportError>
where
    E: RemoteBootstrapExecutor,
    F: FnOnce(RemoteOsKind, RemoteArch) -> Result<LocalHelper, String> + Send + 'static,
{
    ensure_remote_binary_cached_measured(executor, target, cache, resolve_local, on_stage)
        .await
        .map(|(bin, _)| bin)
}

/// Variant of `ensure_remote_binary_cached` returning real phase timings and subprocess counts (`#1413`).
pub async fn ensure_remote_binary_cached_measured<E, F>(
    executor: &E,
    target: CachedBootstrapTarget<'_>,
    cache: &HelperCache,
    resolve_local: F,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<(BootstrappedBinary, HelperBootstrapReport), TransportError>
where
    E: RemoteBootstrapExecutor,
    F: FnOnce(RemoteOsKind, RemoteArch) -> Result<LocalHelper, String> + Send + 'static,
{
    let make_key = |sha: String| RemoteHelperKey {
        route_key: target.route_key.to_owned(),
        expected_host_id: target.expected_host_id,
        version: target.version.to_owned(),
        local_sha256: sha,
    };
    let cache_key = target.local_sha256_hint.map(|sha| make_key(sha.to_owned()));
    if let Some(key) = &cache_key
        && let Some(hit) = cache.get_verified_remote(key)
    {
        return Ok((
            BootstrappedBinary {
                remote_path: hit.remote_path,
                os: hit.os,
                arch: hit.arch,
                used_existing: true,
            },
            HelperBootstrapReport {
                reused_cached_helper: true,
                ..HelperBootstrapReport::default()
            },
        ));
    }
    match ensure_remote_binary_inner(
        executor,
        target.version,
        target.checksum,
        resolve_local,
        on_stage,
    )
    .await
    {
        Ok((bin, report, resolved_sha)) => {
            if let Some(key) = cache_key.or_else(|| resolved_sha.map(make_key)) {
                cache.record_verified_remote(
                    key,
                    VerifiedRemoteHelper {
                        remote_path: bin.remote_path.clone(),
                        os: bin.os,
                        arch: bin.arch,
                        verified_at: std::time::Instant::now(),
                    },
                );
            }
            Ok((bin, report))
        }
        Err(err) => {
            cache.invalidate_on_error(target.route_key, target.expected_host_id, &err);
            Err(err)
        }
    }
}

pub async fn ensure_remote_binary<E, F>(
    executor: &E,
    version: &str,
    checksum: Option<&ReleaseChecksum>,
    resolve_local: F,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<BootstrappedBinary, TransportError>
where
    E: RemoteBootstrapExecutor,
    F: FnOnce(RemoteOsKind, RemoteArch) -> Result<LocalHelper, String> + Send + 'static,
{
    ensure_remote_binary_inner(executor, version, checksum, resolve_local, on_stage)
        .await
        .map(|(bin, _, _)| bin)
}

fn elapsed_ms(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

async fn ensure_remote_binary_inner<E, F>(
    executor: &E,
    version: &str,
    checksum: Option<&ReleaseChecksum>,
    resolve_local: F,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<(BootstrappedBinary, HelperBootstrapReport, Option<String>), TransportError>
where
    E: RemoteBootstrapExecutor,
    F: FnOnce(RemoteOsKind, RemoteArch) -> Result<LocalHelper, String> + Send + 'static,
{
    let mut report = HelperBootstrapReport::default();
    on_stage(BootstrapStage::CheckingBinary);
    let check_started = std::time::Instant::now();
    let (probe, probe_procs) = probe_remote(executor, version).await?;
    report.helper_check_ms = elapsed_ms(check_started);
    report.subprocess_count = report.subprocess_count.saturating_add(probe_procs);
    let (os, arch) = (probe.os, probe.arch);
    let binary = |used_existing| BootstrappedBinary {
        remote_path: probe.binary_path.clone(),
        os,
        arch,
        used_existing,
    };

    if !probe.installed_version_matches
        && os != RemoteOsKind::Windows
        && let Some(release) = checksum
    {
        on_stage(BootstrapStage::DownloadingBinary);
        let dl_started = std::time::Instant::now();
        let dl_script = remote_download_install_script(version, release)?;
        report.subprocess_count = report.subprocess_count.saturating_add(1);
        match executor.exec_script(RemoteShell::Posix, &dl_script).await {
            Ok(_) => {
                report.helper_transfer_ms = elapsed_ms(dl_started);
                return Ok((binary(false), report, Some(release.sha256_hex.to_owned())));
            }
            Err(
                err @ (TransportError::Connect(HostConnectError::BinaryVerifyFailed)
                | TransportError::HelperInTheWay(_)),
            ) => return Err(err),
            Err(_) => {}
        }
    }

    let local = tokio::task::spawn_blocking(move || resolve_local(os, arch))
        .await
        .map_err(|_| TransportError::Closed)?;
    let resolved_sha = local.as_ref().ok().map(|h| h.sha256_hex.clone());

    if probe.installed_version_matches {
        if let Some(in_the_way) = probe.in_the_way {
            return Err(in_the_way.into());
        }
        let other_build = local.ok().filter(|helper| {
            !probe.installed_sha256.is_empty() && helper.sha256_hex != probe.installed_sha256
        });
        if let Some(helper) = other_build {
            let up_started = std::time::Instant::now();
            report.subprocess_count = report.subprocess_count.saturating_add(1);
            match upload(executor, os, version, helper, on_stage).await {
                Ok(()) => {
                    report.helper_transfer_ms = elapsed_ms(up_started);
                    return Ok((binary(false), report, resolved_sha));
                }
                Err(err) if !leaves_helper_usable(&err) => return Err(err),
                Err(_) => {}
            }
        }
        return Ok((binary(true), report, resolved_sha));
    }

    let helper = local.map_err(|detail| TransportError::Bootstrap {
        stage: BootstrapStage::UploadingBinary,
        detail,
    })?;
    let up_started = std::time::Instant::now();
    report.subprocess_count = report.subprocess_count.saturating_add(1);
    upload(executor, os, version, helper, on_stage).await?;
    report.helper_transfer_ms = elapsed_ms(up_started);
    Ok((binary(false), report, resolved_sha))
}

async fn upload<E: RemoteBootstrapExecutor>(
    executor: &E,
    os: RemoteOsKind,
    version: &str,
    helper: LocalHelper,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<(), TransportError> {
    on_stage(BootstrapStage::UploadingBinary);
    let (shell, script) = if os == RemoteOsKind::Windows {
        let script = windows_install_script(version, &helper.sha256_hex)?;
        (RemoteShell::PowerShell, script)
    } else {
        let script = remote_stdin_install_script(version, &helper.sha256_hex)?;
        (RemoteShell::Posix, script)
    };
    let bytes = helper.read().await?;
    match executor.upload_and_install(shell, &script, &bytes).await {
        Err(TransportError::Bootstrap { stage, detail }) => Err(TransportError::Bootstrap {
            stage,
            detail: reported_error(&detail).unwrap_or(&detail).to_owned(),
        }),
        other => other,
    }
}

async fn probe_remote<E: RemoteBootstrapExecutor>(
    executor: &E,
    version: &str,
) -> Result<(RemoteProbeResult, u32), TransportError> {
    let script = remote_probe_script(version)?;
    let answer = executor.exec_script(RemoteShell::Posix, &script).await;
    let not_posix = match answer.and_then(|stdout| parse_remote_probe(&stdout, version)) {
        Ok(probe) if probe.os != RemoteOsKind::Windows => return Ok((probe, 1)),
        Ok(_) => None,
        Err(err @ TransportError::Bootstrap { .. }) => Some(err),
        Err(err) => return Err(err),
    };
    let script = windows_probe_script(version)?;
    let answer = executor.exec_script(RemoteShell::PowerShell, &script).await;
    match answer.and_then(|stdout| parse_remote_probe(&stdout, version)) {
        Ok(probe) => Ok((probe, 2)),
        Err(TransportError::Bootstrap { stage, detail }) => {
            let reported = reported_error(&detail).map(str::to_owned);
            match (reported, not_posix) {
                (None, Some(not_posix)) => Err(not_posix),
                (reported, _) => Err(TransportError::Bootstrap {
                    stage,
                    detail: reported.unwrap_or(detail),
                }),
            }
        }
        Err(err) => Err(err),
    }
}

fn leaves_helper_usable(err: &TransportError) -> bool {
    matches!(
        err,
        TransportError::Bootstrap { .. }
            | TransportError::Timeout
            | TransportError::Io(_)
            | TransportError::Connect(HostConnectError::BinaryVerifyFailed)
            | TransportError::HelperInTheWay(HelperInTheWay::InUse)
    )
}
