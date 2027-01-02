use std::{
    collections::HashSet,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use windows_sys::{
    Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    },
    core::PCWSTR,
    w,
};

use crate::types::TerminalError;

/// Makes `cmd.exe` resolve typed commands from `PATH` only, so a program or
/// script planted in the project folder never shadows a real tool.
const NO_CURRENT_DIRECTORY_COMMAND_SEARCH: (&str, &str) =
    ("NoDefaultCurrentDirectoryInExePath", "1");

/// The standard user variables `cmd.exe` receives when Sage has them, since
/// `cmd.exe` reads no profile to rebuild them. The list is closed: credentials,
/// tool settings and Sage's own variables stay out, except where Antigravity keeps
/// its sign-in, so that a login typed there is the one its chats use. It leaves out the variable
/// above, so a host value can never override that one.
#[rustfmt::skip]
const PASSED_VARIABLES: [&str; 33] = [
    "ComSpec", "PATH", "PATHEXT", "PSModulePath", "TEMP", "TMP",
    "SystemDrive", "SystemRoot", "windir", "OS", "COMPUTERNAME",
    "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS",
    "USERPROFILE", "USERNAME", "USERDOMAIN", "USERDOMAIN_ROAMINGPROFILE",
    "HOMEDRIVE", "HOMEPATH", "HOME", "SESSIONNAME",
    "APPDATA", "LOCALAPPDATA", "ProgramData", "ALLUSERSPROFILE", "PUBLIC",
    "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432",
    "CommonProgramFiles", "CommonProgramFiles(x86)", "CommonProgramW6432",
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
];

/// Windows's limit for one variable's value, in UTF-16 units.
const VARIABLE_UNITS: usize = 32_767;
/// Room for a `PATH` at `VARIABLE_UNITS` beside the other listed variables.
const BLOCK_UNITS: usize = 65_536;

pub(super) fn environment_block() -> Result<Vec<u16>, TerminalError> {
    environment_block_from(|name| {
        if name == "PATH" {
            merged_windows_path(std::env::var_os("PATH"))
        } else {
            std::env::var_os(name)
        }
    })
}

fn merged_windows_path(current: Option<OsString>) -> Option<OsString> {
    let mut completed = current.unwrap_or_default();
    let mut seen: HashSet<OsString> = std::env::split_paths(&completed)
        .map(|folder| {
            folder
                .components()
                .collect::<PathBuf>()
                .into_os_string()
                .to_ascii_lowercase()
        })
        .collect();
    for folder in saved_registry_path_folders() {
        let key = folder
            .components()
            .collect::<PathBuf>()
            .into_os_string()
            .to_ascii_lowercase();
        if !folder.is_absolute() || !seen.insert(key) {
            continue;
        }
        let Ok(joined) = std::env::join_paths([folder]) else {
            continue;
        };
        let extra = usize::from(!completed.is_empty()) + joined.encode_wide().count();
        if completed.encode_wide().count().saturating_add(extra) > VARIABLE_UNITS {
            break;
        }
        if !completed.is_empty() {
            completed.push(";");
        }
        completed.push(joined);
    }
    (!completed.is_empty()).then_some(completed)
}

fn saved_registry_path_folders() -> Vec<PathBuf> {
    [
        (
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
        ),
        (HKEY_CURRENT_USER, w!("Environment")),
    ]
    .into_iter()
    .filter_map(|(hive, subkey)| read_registry_path(hive, subkey))
    .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
    .collect()
}

fn read_registry_path(hive: HKEY, subkey: PCWSTR) -> Option<OsString> {
    let mut value = vec![0_u16; VARIABLE_UNITS];
    let mut bytes = u32::try_from(value.len() * 2).ok()?;
    // SAFETY: `subkey` and `w!("Path")` are NUL-terminated UTF-16 strings and `value` is
    // writable for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            hive,
            subkey,
            w!("Path"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let saved = value
        .get(..bytes as usize / 2)?
        .split(|unit| *unit == 0)
        .next()?;
    (status == 0).then(|| OsString::from_wide(saved))
}

/// Values are copied as UTF-16 unchanged: a value with a NUL or over the
/// variable limit, or one that would take the block over its cap, fails the
/// launch before it is copied.
fn environment_block_from(
    host: impl Fn(&'static str) -> Option<OsString>,
) -> Result<Vec<u16>, TerminalError> {
    let (search, disabled) = NO_CURRENT_DIRECTORY_COMMAND_SEARCH;
    let mut names = Vec::with_capacity(PASSED_VARIABLES.len() + 1);
    names.push(search);
    names.extend(PASSED_VARIABLES);
    // Windows asks for entries sorted by name ignoring case, compared as
    // uppercase ordinals (the order Rust's own `Command` uses).
    names.sort_by_cached_key(|name| name.to_ascii_uppercase());
    let mut block = Vec::new();
    for name in names {
        let value = if name == search {
            OsString::from(disabled)
        } else if let Some(value) = host(name) {
            value
        } else {
            continue;
        };
        // Each value and the block budget are checked before anything is
        // copied, counting `=`, the entry's NUL and the block's final NUL.
        let units = value.encode_wide().count();
        let needed = name.len() + 1 + units + 1;
        if units > VARIABLE_UNITS
            || block.len() + needed + 1 > BLOCK_UNITS
            || value.encode_wide().any(|unit| unit == 0)
        {
            return Err(TerminalError::Backend);
        }
        block.reserve(needed);
        block.extend(name.encode_utf16().chain([u16::from(b'=')]));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn cmd_local_dos_path(path: &Path) -> Result<PathBuf, TerminalError> {
    let path = path.to_str().ok_or(TerminalError::Backend)?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let bytes = path.as_bytes();
    if path.starts_with(r"\\")
        || bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
    {
        return Err(TerminalError::Backend);
    }
    Ok(PathBuf::from(path))
}

pub(super) fn checked_cmd_local_dos_path(path: &Path) -> Result<PathBuf, TerminalError> {
    let dos_path = cmd_local_dos_path(path)?;
    if dos_path
        .canonicalize()
        .map_err(|_| TerminalError::Backend)?
        != path
    {
        return Err(TerminalError::Backend);
    }
    Ok(dos_path)
}

fn validated_shell_path(candidate: &Path) -> Option<PathBuf> {
    let canonical = candidate.canonicalize().ok()?;
    if !canonical.is_absolute() || !canonical.is_file() {
        return None;
    }
    checked_cmd_local_dos_path(&canonical).ok()
}

fn default_windows_powershell() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir"))?;
    let candidate = PathBuf::from(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    validated_shell_path(&candidate)
}

fn find_pwsh_on_host() -> Option<PathBuf> {
    for base_var in ["ProgramW6432", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(base_var) {
            let candidate = PathBuf::from(base)
                .join("PowerShell")
                .join("7")
                .join("pwsh.exe");
            if let Some(found) = validated_shell_path(&candidate) {
                return Some(found);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("pwsh.exe");
            if let Some(found) = validated_shell_path(&candidate) {
                return Some(found);
            }
        }
    }
    None
}

fn default_comspec() -> Option<PathBuf> {
    let comspec = std::env::var_os("ComSpec")?;
    validated_shell_path(Path::new(&comspec))
}

/// Resolves the Windows ConPTY shell: honors an explicit user setting (`powershell`, `pwsh`,
/// `cmd`, or a verified local executable path) and defaults to Windows PowerShell (`powershell.exe`)
/// with `ComSpec` fallback (`T4`).
pub(super) fn resolve_windows_shell(
    shell_override: Option<&str>,
) -> Result<PathBuf, TerminalError> {
    if let Some(raw) = shell_override.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        let resolved = match lower.as_str() {
            "auto" | "default" => None,
            "powershell" | "powershell.exe" => default_windows_powershell(),
            "pwsh" | "pwsh.exe" => find_pwsh_on_host().or_else(default_windows_powershell),
            "cmd" | "cmd.exe" => default_comspec(),
            _ => validated_shell_path(Path::new(raw)),
        };
        if let Some(path) = resolved {
            return Ok(path);
        }
    }
    default_windows_powershell()
        .or_else(default_comspec)
        .ok_or(TerminalError::Backend)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_env_and_cmd_path_fail_closed() {
        let block = environment_block_from(|k| match k {
            "PATH" => Some(OsString::from(r"C:\bin")),
            "SESSIONNAME" => Some(OsString::from("Console")),
            "HOME" => Some(OsString::from(r"C:\Users\akaza")),
            "USERDOMAIN_ROAMINGPROFILE" => Some(OsString::from("AKAZA")),
            "AWS_SECRET_ACCESS_KEY" => Some(OsString::from("secret")),
            _ => None,
        })
        .unwrap();
        let text = String::from_utf16_lossy(&block);
        assert!(text.contains("NoDefaultCurrentDirectoryInExePath=1\0"));
        assert!(text.contains("PATH=C:\\bin\0"));
        assert!(text.contains("SESSIONNAME=Console\0"));
        assert!(text.contains("HOME=C:\\Users\\akaza\0"));
        assert!(text.contains("USERDOMAIN_ROAMINGPROFILE=AKAZA\0"));
        assert!(!text.contains("AWS_SECRET"));
        assert!(
            environment_block_from(
                |k| (k == "PATH").then(|| OsString::from_wide(&[b'a' as u16, 0]))
            )
            .is_err()
        );
        assert!(
            environment_block_from(
                |k| (k == "PATH").then(|| OsString::from("x".repeat(VARIABLE_UNITS + 1)))
            )
            .is_err()
        );
        assert!(environment_block_from(|_| Some(OsString::from("x".repeat(4_000)))).is_err());
        for bad in [
            r"\\server\share\cmd.exe",
            r"\\?\UNC\server\share\cmd.exe",
            r"\\.\C:\Windows\cmd.exe",
            r"relative\cmd.exe",
        ] {
            assert_eq!(
                cmd_local_dos_path(Path::new(bad)),
                Err(TerminalError::Backend)
            );
        }
        assert_eq!(
            cmd_local_dos_path(Path::new(r"\\?\C:\Windows\System32\cmd.exe")),
            Ok(PathBuf::from(r"C:\Windows\System32\cmd.exe"))
        );
    }
}
