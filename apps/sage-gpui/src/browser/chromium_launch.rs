//! OS Chromium/Edge discovery and headless pipe-transport process launch for CDP sessions (`W1`).

#[cfg(unix)]
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[cfg(windows)]
use sage_process::pipe_spawn::{PipedProcess, spawn_with_fd34_pipes};
use serde_json::json;

#[cfg(unix)]
pub(super) struct PipedProcess {
    child: std::process::Child,
}

#[cfg(unix)]
impl PipedProcess {
    pub(super) fn is_alive(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }

    pub(super) fn member_pids(&self) -> Vec<u32> {
        vec![self.child.id()]
    }

    pub(super) fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
impl Drop for PipedProcess {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(unix)]
fn create_cloexec_pipe() -> Result<[i32; 2], std::io::Error> {
    let mut fds = [0i32; 2];
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `fds` is a valid 2-element array; `pipe2(O_CLOEXEC)` sets close-on-exec atomically.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fds)
    }
    #[cfg(not(target_os = "linux"))]
    {
        static PIPE_CLOEXEC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PIPE_CLOEXEC_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: `fds` is a valid 2-element array for POSIX `pipe` followed immediately by `FD_CLOEXEC`.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        for fd in fds {
            // SAFETY: `fd` is a valid open pipe descriptor created above.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: close both newly created descriptors on failure.
                unsafe {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                }
                return Err(err);
            }
        }
        Ok(fds)
    }
}

#[cfg(unix)]
fn spawn_unix_fd34(program: &Path, args: &[String]) -> Result<(PipedProcess, File, File), String> {
    use std::os::unix::io::FromRawFd as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let to_child_fds = create_cloexec_pipe().map_err(|e| format!("pipe(to_child) failed: {e}"))?;
    let from_child_fds = match create_cloexec_pipe() {
        Ok(fds) => fds,
        Err(e) => {
            // SAFETY: close previously opened pipe fds on error.
            unsafe {
                libc::close(to_child_fds[0]);
                libc::close(to_child_fds[1]);
            }
            return Err(format!("pipe(from_child) failed: {e}"));
        }
    };
    let (child_read, parent_write) = (to_child_fds[0], to_child_fds[1]);
    let (parent_read, child_write) = (from_child_fds[0], from_child_fds[1]);
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: closure invokes only async-signal-safe POSIX syscalls before exec.
    unsafe {
        cmd.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(parent_write);
            libc::close(parent_read);
            // Move child descriptors above 4 first so dup2(_, 3) and dup2(_, 4) never clobber each other.
            let tmp_read = libc::fcntl(child_read, libc::F_DUPFD_CLOEXEC, 5);
            if tmp_read < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let tmp_write = libc::fcntl(child_write, libc::F_DUPFD_CLOEXEC, 5);
            if tmp_write < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(child_read);
            libc::close(child_write);
            if libc::dup2(tmp_read, 3) < 0 || libc::dup2(tmp_write, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(tmp_read);
            libc::close(tmp_write);
            let _ = libc::fcntl(3, libc::F_SETFD, 0);
            let _ = libc::fcntl(4, libc::F_SETFD, 0);
            Ok(())
        });
    }
    let child_res = cmd.spawn();
    // SAFETY: close child ends in parent unconditionally.
    unsafe {
        libc::close(child_read);
        libc::close(child_write);
    }
    let child = match child_res {
        Ok(c) => c,
        Err(e) => {
            // SAFETY: close parent ends on spawn failure.
            unsafe {
                libc::close(parent_write);
                libc::close(parent_read);
            }
            return Err(format!(
                "Failed to launch {} via pipe: {e}",
                program.display()
            ));
        }
    };
    // SAFETY: parent uniquely owns both valid pipe fds (both created with FD_CLOEXEC).
    let to_child = unsafe { File::from_raw_fd(parent_write) };
    // SAFETY: parent uniquely owns both valid pipe fds (both created with FD_CLOEXEC).
    let from_child = unsafe { File::from_raw_fd(parent_read) };
    Ok((PipedProcess { child }, to_child, from_child))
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
}

impl LaunchedTarget {
    /// Releases the persistent profile lock file immediately (used when a crashed host is being
    /// replaced while older handles still drop — `P3-5`).
    pub(super) fn release_profile_lock(&mut self) {
        let _ = self.profile_lock.take();
    }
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

/// Detects an installed OS Chromium/Edge binary without spawning any process.
pub(super) fn detect_chromium_binary() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("SAGE_CHROMIUM_PATH") {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let rels = [
            r"Google\Chrome\Application\chrome.exe",
            r"Chromium\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
        ];
        let bases = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"];
        for rel in rels {
            for var in bases {
                if let Some(base) = std::env::var_os(var) {
                    let p = PathBuf::from(base).join(rel);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for path in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ] {
            let p = PathBuf::from(path);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let names = [
            "chromium",
            "chromium-browser",
            "google-chrome",
            "google-chrome-stable",
            "microsoft-edge",
            "microsoft-edge-stable",
        ];
        if let Some(paths) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&paths) {
                if !dir.is_absolute() {
                    continue;
                }
                for name in names {
                    let p = dir.join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Builds the hardened headless Chromium/Edge argv for Sage's CDP preview sidecar.
///
/// Security boundary (`W1`):
/// - **Anonymous OS pipe transport only (`--remote-debugging-pipe`)**: CDP runs exclusively over
///   inherited anonymous pipes (fd 3 / fd 4). No TCP listening port and no `DevToolsActivePort`
///   file are ever created, so no other same-user process (including agent shells) can connect
///   to DevTools or dump signed-in session cookies.
/// - **Password manager & form autofill disabled**: both `Default/Preferences` and
///   `--disable-features` turn off Chromium's built-in credential saving and autofill across all
///   profiles so Sage's vault autofill is never persisted into Chromium's `Login Data`.
/// - **OS process-tree containment**: Windows `JobBoundary` (assigned while suspended before
///   main thread resume) / Linux `PR_SET_PDEATHSIG`, with tab lifecycle governed solely by
///   `BrowserTabLifecycle`.
pub fn build_chromium_launch_args(profile_dir: &Path, width: u32, height: u32) -> Vec<String> {
    build_chromium_launch_args_for_mode(profile_dir, width, height, None)
}

const BASE_DISABLED_FEATURES: &str = "msEdgeSidebarV2,msUndersideButton,msHubApps,msEdgeShoppingAssist,msEdgeCollections,Translate,OptimizationHints,MediaRouter,SpareRendererForSitePerProcess,BackForwardCache,PasswordManager,AutofillServerCommunication,AutofillEnableAccountWalletStorage";
const SANDBOX_EXTRA_DISABLED_FEATURES: &str = "Prerender2";

fn sandbox_allowed_host_port(allowed_url: &str) -> Option<String> {
    let parsed = url::Url::parse(allowed_url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    Some(format!("{host}:{port}"))
}

/// Strips `"Headless"` from a real Chromium User-Agent string (`HeadlessChrome/` -> `Chrome/`).
pub(super) fn normalize_browser_user_agent(raw: &str) -> String {
    raw.replace("HeadlessChrome/", "Chrome/")
}

fn detect_binary_chrome_major(binary: Option<&Path>) -> String {
    binary
        .and_then(Path::parent)
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let s = e.file_name().to_str()?.to_owned();
            let mut it = s.split('.');
            let maj = it.next()?.parse::<u32>().ok()?;
            (it.clone().count() == 3 && it.all(|p| p.parse::<u32>().is_ok())).then_some(maj)
        })
        .max()
        .map_or_else(|| "136".to_owned(), |n| n.to_string())
}

fn default_chrome_user_agent(major: &str) -> String {
    let os = if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_os = "windows") {
        "Windows NT 10.0; Win64; x64"
    } else {
        "X11; Linux x86_64"
    };
    format!(
        "Mozilla/5.0 ({os}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    )
}

pub fn build_chromium_launch_args_for_mode(
    profile_dir: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
) -> Vec<String> {
    build_launch_args_inner(
        profile_dir,
        width,
        height,
        artifact_sandbox_allowed_url,
        None,
    )
}

fn build_launch_args_inner(
    profile_dir: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
    binary: Option<&Path>,
) -> Vec<String> {
    let sb = artifact_sandbox_allowed_url.is_some();
    let disabled_features = if sb {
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
        disabled_features.as_str(),
        "--remote-debugging-pipe",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if let Some(allowed_url) = artifact_sandbox_allowed_url {
        let bypass = match sandbox_allowed_host_port(allowed_url) {
            Some(hp) => format!("--proxy-bypass-list=<-loopback>;{hp}"),
            None => "--proxy-bypass-list=<-loopback>".to_owned(),
        };
        args.extend(
            [
                "--mute-audio",
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                "--proxy-server=http://127.0.0.1:9",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        args.push(bypass);
    } else {
        let ua = default_chrome_user_agent(&detect_binary_chrome_major(binary));
        args.push(format!("--user-agent={ua}"));
    }
    args.push(format!("--user-data-dir={}", profile_dir.display()));
    args.push(format!("--window-size={width},{height}"));
    args.push("about:blank".to_owned());
    args
}

/// Spawns headless Chromium/Edge connected exclusively over anonymous pipes (fd 3 / fd 4)
/// with OS process-tree containment. Cleans up deterministically on any error.
pub(super) fn spawn_headless_target(
    binary: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
    profile: Option<PreparedProfile>,
) -> Result<LaunchedTarget, String> {
    sweep_stale_profiles();
    let (profile_dir, ephemeral_profile, profile_lock) = match profile {
        Some(p) => p.into_parts(),
        None => prepare_ephemeral_profile()?.into_parts(),
    };
    let args = build_launch_args_inner(
        &profile_dir,
        width,
        height,
        artifact_sandbox_allowed_url,
        Some(binary),
    );
    let job_cap = if artifact_sandbox_allowed_url.is_some() {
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
    let target = LaunchedTarget {
        process,
        bus: Arc::clone(&bus),
        profile_dir,
        ephemeral_profile,
        profile_lock,
    };
    bus.send_command_timeout(None, "Browser.getVersion", json!({}), LAUNCH_TIMEOUT)
        .map_err(|e| {
            format!(
                "Chromium DevTools pipe failed to initialize: {}",
                e.into_message()
            )
        })?;
    Ok(target)
}
