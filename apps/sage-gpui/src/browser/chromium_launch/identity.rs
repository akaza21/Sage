//! Consistent Chromium client-hint identity derived from `Browser.getVersion` + OS version (`P2-7`, `P3-16`).

use serde_json::{Value, json};

#[cfg(target_os = "windows")]
fn os_platform_version() -> String {
    #[repr(C)]
    struct RtlOsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        csd: [u16; 128],
    }
    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;
    let mut info = RtlOsVersionInfoW {
        size: std::mem::size_of::<RtlOsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform_id: 0,
        csd: [0; 128],
    };
    // SAFETY: `ntdll.dll` is loaded in all Win32 processes; `dwOSVersionInfoSize` is set above.
    let ok = unsafe {
        windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!("ntdll.dll"))
            .ok()
            .and_then(|h| {
                windows::Win32::System::LibraryLoader::GetProcAddress(
                    h,
                    windows::core::s!("RtlGetVersion"),
                )
            })
            .is_some_and(|p| {
                let f: RtlGetVersionFn = std::mem::transmute(p);
                f(&mut info) == 0
            })
    };
    if !ok {
        return "10.0.0".to_owned();
    }
    if info.major < 10 {
        return format!("{}.{}.0", info.major, info.minor);
    }
    match info.build {
        26100.. => "19.0.0",
        22621.. => "15.0.0",
        22000.. => "14.0.0",
        19045.. => "10.0.0",
        19041.. => "8.0.0",
        _ => "1.0.0",
    }
    .to_owned()
}

#[cfg(unix)]
fn os_platform_version() -> String {
    // SAFETY: `libc::utsname` is plain bytes; zero-init and `uname` write valid NUL-terminated strings.
    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: `uts` is a valid aligned pointer to `libc::utsname`.
    if unsafe { libc::uname(&mut uts) } != 0 {
        return if cfg!(target_os = "macos") {
            "14.0.0"
        } else {
            "6.0.0"
        }
        .to_owned();
    }
    // SAFETY: `uts.release` is NUL-terminated by `libc::uname`.
    let rel = unsafe { std::ffi::CStr::from_ptr(uts.release.as_ptr()) }.to_string_lossy();
    let mut nums = rel
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse::<u32>().ok());
    let (maj, min, pat) = (
        nums.next().unwrap_or(6),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
    );
    if cfg!(target_os = "macos") {
        format!("{}.{min}.0", maj.saturating_sub(9).max(11))
    } else {
        format!("{maj}.{min}.{pat}")
    }
}

/// Derives one consistent Chromium client-hint identity (`P2-7`, `P3-16`) directly from
/// `Browser.getVersion` + the real OS version/architecture for pages, iframes, and all workers.
pub(in crate::browser) fn build_client_identity(version_info: &Value) -> Option<Value> {
    const GREASE_CHARS: [&str; 11] = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
    const GREASE_VERS: [&str; 3] = ["8", "99", "24"];
    let ua = version_info["userAgent"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .replace("HeadlessChrome/", "Chrome/");
    let full = version_info["product"]
        .as_str()
        .and_then(|p| p.split('/').nth(1))
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .or_else(|| ua.split("Chrome/").nth(1)?.split_whitespace().next())?;
    let major_num: u32 = full.split('.').next()?.parse().ok()?;
    let major = major_num.to_string();
    let idx = major_num as usize;
    let grease = format!(
        "Not{}A{}Brand",
        GREASE_CHARS[idx % 11],
        GREASE_CHARS[(idx + 1) % 11]
    );
    let gv = GREASE_VERS[idx % 3];
    let platform = if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm"
    } else {
        "x86"
    };
    let bitness = if cfg!(target_pointer_width = "64") {
        "64"
    } else {
        "32"
    };
    Some(json!({
        "userAgent": ua,
        "userAgentMetadata": {
            "brands": [
                { "brand": "Google Chrome", "version": major },
                { "brand": "Chromium", "version": major },
                { "brand": grease, "version": gv }
            ],
            "fullVersionList": [
                { "brand": "Google Chrome", "version": full },
                { "brand": "Chromium", "version": full },
                { "brand": grease, "version": format!("{gv}.0.0.0") }
            ],
            "fullVersion": full,
            "platform": platform,
            "platformVersion": os_platform_version(),
            "architecture": arch,
            "model": "",
            "mobile": false,
            "bitness": bitness,
            "wow64": false
        }
    }))
}
