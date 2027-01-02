//! OS Chromium/Edge discovery and headless pipe-transport process launch for CDP sessions (`W1`).

mod identity;
pub(super) use identity::{ClientIdentity, identity_live_probe_count, probe_startup_identity};

#[cfg(unix)]
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(windows)]
use sage_process::pipe_spawn::{PipedProcess, spawn_with_fd34_pipes};
#[cfg(unix)]
use sage_process::process_group::{self, ProcessGroup};
use serde_json::json;

#[cfg(unix)]
const UNIX_GROUP_TERM_GRACE: Duration = Duration::from_millis(300);

#[cfg(unix)]
pub(super) struct PipedProcess {
    child: std::process::Child,
    group: Option<ProcessGroup>,
}

#[cfg(unix)]
impl PipedProcess {
    pub(super) fn is_alive(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }

    pub(super) fn member_pids(&self) -> Vec<u32> {
        let mut pids = self.group.map(|g| g.member_pids(64)).unwrap_or_default();
        if pids.is_empty() {
            pids.push(self.child.id());
        }
        pids
    }

    pub(super) fn terminate(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            if let Some(group) = self.group.take() {
                group.terminate_gracefully(UNIX_GROUP_TERM_GRACE);
            }
            if self.child.try_wait().ok().flatten().is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }
}

#[cfg(unix)]
impl Drop for PipedProcess {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(unix)]
fn spawn_unix_fd34(program: &Path, args: &[String]) -> Result<(PipedProcess, File, File), String> {
    use std::os::fd::{AsRawFd as _, OwnedFd};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let (child_read, parent_write) =
        std::io::pipe().map_err(|e| format!("pipe(to_child) failed: {e}"))?;
    let (parent_read, child_write) =
        std::io::pipe().map_err(|e| format!("pipe(from_child) failed: {e}"))?;
    let (read_fd, write_fd) = (child_read.as_raw_fd(), child_write.as_raw_fd());
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    process_group::isolate(&mut cmd);
    // SAFETY: closure invokes only async-signal-safe POSIX syscalls before exec.
    unsafe {
        cmd.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // Move child descriptors above 4 first so dup2(_, 3) and dup2(_, 4) never clobber each other.
            let tmp_read = libc::fcntl(read_fd, libc::F_DUPFD_CLOEXEC, 5);
            let tmp_write = libc::fcntl(write_fd, libc::F_DUPFD_CLOEXEC, 5);
            if tmp_read < 0
                || tmp_write < 0
                || libc::dup2(tmp_read, 3) < 0
                || libc::dup2(tmp_write, 4) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch {} via pipe: {e}", program.display()))?;
    let group = ProcessGroup::led_by(child.id()).ok();
    Ok((
        PipedProcess { child, group },
        OwnedFd::from(parent_write).into(),
        OwnedFd::from(parent_read).into(),
    ))
}

use super::cdp_pipe::CdpPipeBus;
use super::profile::{
    PreparedProfile, prepare_ephemeral_profile, remove_profile_dir_retry, sweep_stale_profiles,
};

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct LaunchedTarget {
    pub process: PipedProcess,
    pub bus: Arc<CdpPipeBus>,
    pub profile_dir: PathBuf,
    pub ephemeral_profile: bool,
    pub profile_lock: Option<std::fs::File>,
    pub version_info: serde_json::Value,
}

impl Drop for LaunchedTarget {
    fn drop(&mut self) {
        self.process.terminate();
        if self.ephemeral_profile {
            remove_profile_dir_retry(&self.profile_dir);
        }
        let _ = self.profile_lock.take();
    }
}

static CACHED_CHROMIUM_BIN: Mutex<Option<PathBuf>> = Mutex::new(None);
static STALE_SWEEP_RUNNING: AtomicBool = AtomicBool::new(false);

pub(super) fn detect_chromium_binary() -> Option<PathBuf> {
    let mut slot = sage_core::sync::lock(&CACHED_CHROMIUM_BIN);
    if let Some(p) = slot.as_ref().filter(|p| p.is_file()) {
        return Some(p.clone());
    }
    let env = crate::platform::ChromiumDiscoveryEnv::from_process_env();
    *slot =
        crate::platform::chromium_binary_candidates(crate::platform::TargetPlatform::CURRENT, &env)
            .into_iter()
            .find(|path| path.is_file());
    slot.clone()
}

fn spawn_stale_profile_sweep() {
    if STALE_SWEEP_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    if std::thread::Builder::new()
        .name("sage-profile-sweep".into())
        .spawn(|| {
            sweep_stale_profiles();
            STALE_SWEEP_RUNNING.store(false, Ordering::Release);
        })
        .is_err()
    {
        STALE_SWEEP_RUNNING.store(false, Ordering::Release);
    }
}

const BASE_DISABLED_FEATURES: &str = "msEdgeSidebarV2,msUndersideButton,msHubApps,msEdgeShoppingAssist,msEdgeCollections,Translate,OptimizationHints,MediaRouter,SpareRendererForSitePerProcess,BackForwardCache,PasswordManager,AutofillServerCommunication,AutofillEnableAccountWalletStorage";
const SANDBOX_EXTRA_DISABLED_FEATURES: &str = "Prerender2";

fn sandbox_allowed_host_port(allowed_url: &str) -> Option<String> {
    let parsed = url::Url::parse(allowed_url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    Some(format!("{host}:{port}"))
}

/// Builds the hardened headless Chromium/Edge argv for Sage's CDP preview sidecar (`W1`).
pub fn build_chromium_launch_args_for_mode(
    profile_dir: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
    display_scale: Option<f64>,
    proxy_socks5_port: Option<u16>,
) -> Vec<String> {
    build_chromium_launch_args_full(
        profile_dir,
        width,
        height,
        artifact_sandbox_allowed_url,
        false,
        display_scale,
        proxy_socks5_port,
    )
}

pub(super) fn build_chromium_launch_args_full(
    profile_dir: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
    sandbox_allow_audio: bool,
    display_scale: Option<f64>,
    proxy_socks5_port: Option<u16>,
) -> Vec<String> {
    let sb = artifact_sandbox_allowed_url.is_some();
    let disabled = if sb {
        format!("--disable-features={BASE_DISABLED_FEATURES},{SANDBOX_EXTRA_DISABLED_FEATURES}")
    } else {
        format!("--disable-features={BASE_DISABLED_FEATURES}")
    };
    let mut args: Vec<String> = [
        "--headless=new",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-sync",
        "--disable-default-apps",
        "--disable-component-update",
        "--disable-component-extensions-with-background-pages",
        "--disable-client-side-phishing-detection",
        "--metrics-recording-only",
        "--no-pings",
        "--disable-blink-features=AutomationControlled",
        if sb {
            "--renderer-process-limit=2"
        } else {
            "--renderer-process-limit=12"
        },
        "--remote-debugging-pipe",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.push(disabled);
    if let Some(allowed_url) = artifact_sandbox_allowed_url {
        let bypass = match sandbox_allowed_host_port(allowed_url) {
            Some(hp) => format!("--proxy-bypass-list=<-loopback>;{hp}"),
            None => "--proxy-bypass-list=<-loopback>".to_owned(),
        };
        if sandbox_allow_audio {
            args.push("--autoplay-policy=no-user-gesture-required".to_owned());
        } else {
            args.push("--mute-audio".to_owned());
        }
        args.extend([
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1".to_owned(),
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
            "--proxy-server=http://127.0.0.1:9".to_owned(),
            bypass,
        ]);
    } else {
        if let Some(scale) = display_scale.filter(|s| s.is_finite() && *s > 0.0) {
            let clamped = (scale.clamp(1.0, 4.0) * 100.0).round() / 100.0;
            args.push(format!("--force-device-scale-factor={clamped}"));
        }
        if let Some(port) = proxy_socks5_port.filter(|&p| p > 0) {
            // Send all traffic (including localhost/127.0.0.1/::1 via `<-loopback>`) through the
            // per-host local SOCKS5 proxy, which forwards loopback exclusively to the remote host
            // and dials public web pages directly from this machine.
            args.push(format!("--proxy-server=socks5://127.0.0.1:{port}"));
            args.push("--proxy-bypass-list=<-loopback>".to_owned());
        }
    }
    args.extend([
        format!("--user-data-dir={}", profile_dir.display()),
        format!("--window-size={width},{height}"),
        "about:blank".to_owned(),
    ]);
    args
}

/// Spawns headless Chromium/Edge connected exclusively over anonymous pipes (fd 3 / fd 4)
/// with OS process-tree containment. Cleans up deterministically on any error.
pub(super) fn spawn_headless_target(
    binary: &Path,
    width: u32,
    height: u32,
    display_scale: Option<f64>,
    sandbox: Option<(&str, bool)>,
    profile: Option<PreparedProfile>,
    proxy_socks5_port: Option<u16>,
) -> Result<LaunchedTarget, String> {
    let (artifact_sandbox_allowed_url, sandbox_allow_audio) =
        sandbox.map_or((None, false), |(url, audio)| (Some(url), audio));
    let (profile_dir, ephemeral_profile, profile_lock) = match profile {
        Some(p) => p.into_parts(),
        None => prepare_ephemeral_profile()?.into_parts(),
    };
    let args = build_chromium_launch_args_full(
        &profile_dir,
        width,
        height,
        artifact_sandbox_allowed_url,
        sandbox_allow_audio,
        display_scale,
        proxy_socks5_port,
    );
    #[cfg(windows)]
    let job_cap: u32 = if artifact_sandbox_allowed_url.is_some() {
        32
    } else {
        64
    };
    #[cfg(windows)]
    let spawned = spawn_with_fd34_pipes(binary, &args, job_cap)
        .map_err(|e| format!("Failed to launch {} via pipe: {e:?}", binary.display()));
    #[cfg(unix)]
    let spawned = spawn_unix_fd34(binary, &args);
    let (process, to_child, from_child) = spawned.inspect_err(|_| {
        if ephemeral_profile {
            remove_profile_dir_retry(&profile_dir);
        }
    })?;
    let bus = CdpPipeBus::start(to_child, from_child);
    let mut target = LaunchedTarget {
        process,
        bus: Arc::clone(&bus),
        profile_dir,
        ephemeral_profile,
        profile_lock,
        version_info: serde_json::Value::Null,
    };
    target.version_info = bus
        .send_command_timeout(None, "Browser.getVersion", json!({}), LAUNCH_TIMEOUT)
        .map_err(|e| {
            format!(
                "Chromium DevTools pipe failed to initialize: {}",
                e.into_message()
            )
        })?;
    spawn_stale_profile_sweep();
    Ok(target)
}
