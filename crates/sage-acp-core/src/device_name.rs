//! Cross-platform OS device / machine name auto-detection.
//!
//! Reads the host machine name via native OS APIs (`GetComputerNameExW` on Windows,
//! `gethostname` on Unix) with standard environment variable fallbacks, returning a
//! clean, bounded, display-ready device name (e.g. `"Akaza"`, `"MacBook-Pro"`).

const MAX_DEVICE_NAME_CHARS: usize = 64;
pub const FALLBACK_DEVICE_NAME: &str = "This computer";

/// Detects the current host's human-friendly device name from the OS.
pub fn detect_local_device_name() -> String {
    os_computer_name()
        .or_else(env_computer_name)
        .and_then(|raw| sanitize_device_name(&raw))
        .unwrap_or_else(|| FALLBACK_DEVICE_NAME.to_owned())
}

/// Normalizes a candidate device name into a safe, bounded single-line label.
pub fn sanitize_device_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_local = trimmed
        .strip_suffix(".local")
        .or_else(|| trimmed.strip_suffix(".LOCAL"))
        .or_else(|| trimmed.strip_suffix(".lan"))
        .unwrap_or(trimmed);
    let cleaned: String = without_local
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_DEVICE_NAME_CHARS)
        .collect();
    let final_str = cleaned.trim();
    if final_str.is_empty() {
        return None;
    }
    Some(normalize_case(final_str))
}

/// Converts ALL-CAPS Windows NetBIOS names (e.g. `AKAZA` -> `Akaza`) into friendly
/// title case while leaving intentionally mixed-case hostnames untouched.
fn normalize_case(name: &str) -> String {
    let has_alpha = name.chars().any(char::is_alphabetic);
    let all_upper = has_alpha
        && name
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(char::is_uppercase);
    if !all_upper || name.chars().count() < 3 {
        return name.to_owned();
    }
    // Preserve acronym-like names with digits/hyphens such as `DEV-01` or `PC-2`.
    if name.contains('-') || name.chars().any(|c| c.is_ascii_digit()) {
        return name.to_owned();
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(name.len());
    out.extend(first.to_uppercase());
    for ch in chars {
        out.extend(ch.to_lowercase());
    }
    out
}

#[cfg(windows)]
fn os_computer_name() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };

    let mut len: u32 = 0;
    // SAFETY: Querying required buffer length with a null pointer is documented Win32 usage.
    unsafe {
        GetComputerNameExW(ComputerNameDnsHostname, std::ptr::null_mut(), &mut len);
    }
    if len == 0 || len > 512 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` has capacity `len` u16 elements as returned by the size query above.
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut len) };
    if ok == 0 || len == 0 {
        return None;
    }
    let slice_len = (len as usize).min(buf.len());
    String::from_utf16(&buf[..slice_len]).ok()
}

#[cfg(unix)]
fn os_computer_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is a valid writable stack buffer of length `buf.len()`.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    std::str::from_utf8(&buf[..nul]).ok().map(str::to_owned)
}

#[cfg(not(any(windows, unix)))]
fn os_computer_name() -> Option<String> {
    None
}

fn env_computer_name() -> Option<String> {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            return Some(val);
        }
    }
    None
}
