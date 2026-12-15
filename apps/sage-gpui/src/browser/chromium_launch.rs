//! OS Chromium/Edge discovery and headless process launch helpers for CDP sessions.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use sage_process::job::JobBoundary;
use serde_json::Value;
use uuid::Uuid;

use super::cdp_ws::parse_loopback_ws_url;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const HTTP_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_STDERR_BYTES: usize = 64 * 1024;
pub(super) const MAX_TARGETS_BYTES: usize = 512 * 1024;
const MAX_STALE_SWEEP_ENTRIES: usize = 512;
const STALE_PROFILE_AGE: Duration = Duration::from_secs(3600);
const PROFILE_CLEANUP_ATTEMPTS: usize = 6;
const PROFILE_CLEANUP_RETRY_DELAY: Duration = Duration::from_millis(40);

pub(super) struct LaunchedTarget {
    pub child: Child,
    #[cfg(windows)]
    pub job: Option<JobBoundary>,
    pub profile_dir: PathBuf,
    pub browser_ws: String,
    pub page_ws: String,
}

impl Drop for LaunchedTarget {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            let _ = job.terminate();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        remove_profile_dir_retry(&self.profile_dir);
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
        let bases = [
            std::env::var_os("ProgramFiles").map(PathBuf::from),
            std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        ];
        // Prefer Chrome/Chromium over Edge on Windows (Edge spawns extra sidebar/hub/shopping
        // background processes even in headless mode).
        let rels = [
            r"Google\Chrome\Application\chrome.exe",
            r"Chromium\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
        ];
        for rel in rels {
            for base in bases.iter().flatten() {
                let candidate = base.join(rel);
                if candidate.is_file() {
                    return Some(candidate);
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

struct LaunchGuard {
    child: Option<Child>,
    #[cfg(windows)]
    job: Option<JobBoundary>,
    profile_dir: PathBuf,
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            let _ = job.terminate();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        remove_profile_dir_retry(&self.profile_dir);
    }
}

pub(super) fn remove_profile_dir_retry(path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    for attempt in 0..PROFILE_CLEANUP_ATTEMPTS {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt + 1 < PROFILE_CLEANUP_ATTEMPTS => {
                thread::sleep(PROFILE_CLEANUP_RETRY_DELAY);
            }
            Err(_) => return,
        }
    }
}

fn sweep_stale_profiles() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.take(MAX_STALE_SWEEP_ENTRIES).flatten() {
        if !entry.file_name().to_string_lossy().starts_with("sage-cdp-") {
            continue;
        }
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_PROFILE_AGE);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn create_profile_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|e| format!("Failed to create temporary browser profile: {e}"))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
            .map_err(|e| format!("Failed to create temporary browser profile: {e}"))
    }
}

/// Builds the hardened headless Chromium/Edge argv for Sage's CDP preview sidecar.
///
/// Security boundary:
/// - **Loopback-only ephemeral port**: binds strictly to `127.0.0.1` via
///   `--remote-debugging-address=127.0.0.1` and `--remote-debugging-port=0` (OS-assigned
///   ephemeral port, never a predictable port or `0.0.0.0`).
/// - **Why not `--remote-debugging-pipe`?**: On Windows, Chromium's pipe transport requires
///   inheriting POSIX fd 3/4 via undocumented MSVCRT `lpReserved2` startup tables not exposed
///   by `std::process::Command` and varies across Chrome/Edge headless builds. Loopback +
///   ephemeral port works uniformly across Windows, macOS, and Linux.
/// - **No wildcard origins**: `--remote-allow-origins` is deliberately omitted so Chromium
///   rejects browser-originated cross-origin WebSocket upgrades (CSWSH / DNS rebinding)
///   carrying an `Origin` header, while permitting Sage's native loopback `CdpWs` client
///   which sends no `Origin` header.
/// - **Isolation & teardown**: each launch uses a fresh per-session temp `--user-data-dir`
///   (`0700` on Unix), OS process-tree containment (Windows `JobBoundary` / Linux
///   `PR_SET_PDEATHSIG`), matching-port loopback WS validation, and 60 s idle-sleep teardown.
pub fn build_chromium_launch_args(profile_dir: &Path, width: u32, height: u32) -> Vec<String> {
    build_chromium_launch_args_for_mode(profile_dir, width, height, None)
}

const BASE_DISABLED_FEATURES: &str = "msEdgeSidebarV2,msUndersideButton,msHubApps,msEdgeShoppingAssist,msEdgeCollections,Translate,OptimizationHints,MediaRouter,SpareRendererForSitePerProcess,BackForwardCache";
const SANDBOX_EXTRA_DISABLED_FEATURES: &str =
    "AutofillServerCommunication,AutofillEnableAccountWalletStorage,Prerender2";

fn sandbox_allowed_host_port(allowed_url: &str) -> Option<String> {
    let parsed = url::Url::parse(allowed_url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    Some(format!("{host}:{port}"))
}

/// Builds headless Chromium/Edge argv for either standard preview or locked-down HTML artifact
/// sandbox mode (DNS blackholed outside `127.0.0.1`, non-proxied WebRTC UDP disabled, all
/// outbound TCP — including loopback except the preview server's exact `host:port` — routed to
/// dead discard proxy `127.0.0.1:9`, and autofill/prerender features disabled).
pub fn build_chromium_launch_args_for_mode(
    profile_dir: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
) -> Vec<String> {
    let artifact_sandbox = artifact_sandbox_allowed_url.is_some();
    let disabled_features = if artifact_sandbox {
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
        "--mute-audio",
        "--renderer-process-limit=2",
        disabled_features.as_str(),
        "--remote-debugging-address=127.0.0.1",
        "--remote-debugging-port=0",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if let Some(allowed_url) = artifact_sandbox_allowed_url {
        args.push("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1".to_owned());
        args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned());
        args.push("--proxy-server=http://127.0.0.1:9".to_owned());
        let bypass = match sandbox_allowed_host_port(allowed_url) {
            Some(hp) => format!("--proxy-bypass-list=<-loopback>;{hp}"),
            None => "--proxy-bypass-list=<-loopback>".to_owned(),
        };
        args.push(bypass);
    }
    args.push(format!("--user-data-dir={}", profile_dir.display()));
    args.push(format!("--window-size={width},{height}"));
    args.push("about:blank".to_owned());
    args
}

/// Spawns headless Chromium/Edge with an isolated temp profile and OS containment.
/// Cleans up deterministically on any error.
pub(super) fn spawn_headless_target(
    binary: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
) -> Result<LaunchedTarget, String> {
    sweep_stale_profiles();
    let profile_dir = std::env::temp_dir().join(format!("sage-cdp-{}", Uuid::new_v4()));
    create_profile_dir(&profile_dir)?;

    let mut cmd = Command::new(binary);
    cmd.args(build_chromium_launch_args_for_mode(
        &profile_dir,
        width,
        height,
        artifact_sandbox_allowed_url,
    ))
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(sage_process::console::CREATION_FLAGS);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        let set_pdeathsig = || {
            // SAFETY: `prctl(PR_SET_PDEATHSIG, SIGKILL)` is async-signal-safe and takes one signal.
            if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        };
        // SAFETY: `set_pdeathsig` only invokes the async-signal-safe `prctl` syscall before exec.
        unsafe {
            cmd.pre_exec(set_pdeathsig);
        }
    }

    let child = cmd.spawn().map_err(|e| {
        remove_profile_dir_retry(&profile_dir);
        format!("Failed to launch Chromium ({}): {e}", binary.display())
    })?;
    let mut guard = LaunchGuard {
        child: Some(child),
        #[cfg(windows)]
        job: None,
        profile_dir,
    };
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        if let Some(child_ref) = guard.child.as_ref() {
            let job = JobBoundary::create(32)
                .map_err(|e| format!("Failed to create Chromium job boundary: {e:?}"))?;
            // SAFETY: `child_ref` is a live owned process handle valid for this call.
            unsafe { job.assign(child_ref.as_raw_handle()) }
                .map_err(|e| format!("Failed to assign Chromium to job boundary: {e:?}"))?;
            guard.job = Some(job);
        }
    }

    let stderr = guard
        .child
        .as_mut()
        .and_then(|c| c.stderr.take())
        .ok_or_else(|| "Failed to capture Chromium stderr".to_owned())?;
    let browser_ws = wait_for_devtools_ws(stderr)?;
    let page_ws = resolve_page_target_ws(&browser_ws)?;
    let child = guard.child.take().ok_or("Missing browser process")?;
    #[cfg(windows)]
    let job = guard.job.take();
    let profile_dir = std::mem::take(&mut guard.profile_dir);
    Ok(LaunchedTarget {
        child,
        #[cfg(windows)]
        job,
        profile_dir,
        browser_ws,
        page_ws,
    })
}

fn wait_for_devtools_ws(stderr: ChildStderr) -> Result<String, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut total = 0usize;
        let mut line = String::new();
        while total < MAX_STDERR_BYTES {
            let remaining = MAX_STDERR_BYTES.saturating_sub(total);
            line.clear();
            let Ok(n) = reader.by_ref().take(remaining as u64).read_line(&mut line) else {
                break;
            };
            if n == 0 {
                break;
            }
            total = total.saturating_add(n);
            if let Some(idx) = line.find("DevTools listening on ") {
                let url = line[idx + "DevTools listening on ".len()..]
                    .trim()
                    .to_owned();
                let _ = tx.send(Ok(url));
                return;
            }
        }
        let _ = tx.send(Err(
            "Chromium exited before opening DevTools port".to_owned()
        ));
    });
    rx.recv_timeout(LAUNCH_TIMEOUT)
        .map_err(|_| "Timed out waiting for headless Chromium DevTools port".to_owned())?
}

fn resolve_page_target_ws(browser_ws: &str) -> Result<String, String> {
    let (addr, host_hdr, _) = parse_loopback_ws_url(browser_ws)?;
    let req = format!("GET /json/list HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\r\n");
    for _ in 0..25 {
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT) {
            let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
            let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut buf = Vec::new();
                let _ = stream.take(MAX_TARGETS_BYTES as u64).read_to_end(&mut buf);
                if let Some(ws) = extract_page_ws(&String::from_utf8_lossy(&buf))
                    && let Ok((page_addr, _, _)) = parse_loopback_ws_url(&ws)
                    && page_addr == addr
                {
                    return Ok(ws);
                }
            }
        }
        thread::sleep(Duration::from_millis(35));
    }
    Err("No inspectable Chromium page target found on /json/list".to_owned())
}

fn extract_page_ws(http_response: &str) -> Option<String> {
    let body = http_response.split_once("\r\n\r\n")?.1.trim();
    let (start, end) = (body.find('[')?, body.rfind(']')?);
    let targets = serde_json::from_str::<Vec<Value>>(&body[start..=end]).ok()?;
    targets.iter().find_map(|t| {
        (t.get("type").and_then(Value::as_str) == Some("page"))
            .then(|| t.get("webSocketDebuggerUrl").and_then(Value::as_str))
            .flatten()
            .map(str::to_owned)
    })
}
