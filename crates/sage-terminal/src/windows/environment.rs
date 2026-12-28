use std::{
    ffi::OsString,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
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
const PASSED_VARIABLES: [&str; 30] = [
    "ComSpec", "PATH", "PATHEXT", "PSModulePath", "TEMP", "TMP",
    "SystemDrive", "SystemRoot", "windir", "OS", "COMPUTERNAME",
    "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS",
    "USERPROFILE", "USERNAME", "USERDOMAIN", "HOMEDRIVE", "HOMEPATH",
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
    environment_block_from(std::env::var_os)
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
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn windows_env_and_cmd_path_fail_closed() {
        let block =
            environment_block_from(|k| (k == "PATH").then(|| OsString::from(r"C:\bin"))).unwrap();
        let text = String::from_utf16_lossy(&block);
        assert!(text.contains("NoDefaultCurrentDirectoryInExePath=1\0"));
        assert!(text.contains("PATH=C:\\bin\0"));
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
