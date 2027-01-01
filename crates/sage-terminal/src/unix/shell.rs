//! Nothing here comes from the WebView, and an unusable value fails closed.

use std::{
    ffi::OsString,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
};

use crate::types::{ShellFault, TerminalError};

const ENV_VALUE_BYTES: usize = 8_192;
const ENV_TOTAL_BYTES: usize = 16_384;

pub(super) struct LoginShell {
    /// The path as the user set it, for argv[0], SHELL and the dock label.
    pub(super) declared: PathBuf,
    /// The resolved file that was checked and is executed.
    pub(super) executable: PathBuf,
}

const USUAL_SHELLS: [&str; 3] = if cfg!(target_os = "macos") {
    ["/bin/zsh", "/bin/bash", "/bin/sh"]
} else {
    ["/bin/bash", "/usr/bin/bash", "/bin/sh"]
};

pub(super) fn login_shell() -> Result<LoginShell, TerminalError> {
    login_shell_from(std::env::var_os("SHELL"))
}

fn login_shell_from(declared: Option<OsString>) -> Result<LoginShell, TerminalError> {
    match declared.filter(|shell| !shell.is_empty()) {
        Some(declared) => usable_shell(declared.into()),
        None => USUAL_SHELLS
            .iter()
            .find_map(|shell| usable_shell(shell.into()).ok())
            .ok_or(TerminalError::Shell(ShellFault::Missing)),
    }
}

fn usable_shell(declared: PathBuf) -> Result<LoginShell, TerminalError> {
    if !declared.is_absolute() {
        return Err(TerminalError::Shell(ShellFault::NotAFullPath));
    }
    let missing = |_| TerminalError::Shell(ShellFault::Missing);
    let executable = declared.canonicalize().map_err(missing)?;
    let metadata = executable.metadata().map_err(missing)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(TerminalError::Shell(ShellFault::NotAProgram));
    }
    match std::fs::read_to_string("/etc/shells") {
        Ok(listed) if listed_shell(&listed, &declared, &executable) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(TerminalError::Shell(ShellFault::NotListed)),
    }
    Ok(LoginShell {
        declared,
        executable,
    })
}

fn listed_shell(listed: &str, declared: &Path, executable: &Path) -> bool {
    listed
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('/'))
        .any(|line| {
            let entry = Path::new(line);
            entry == declared || entry.canonicalize().is_ok_and(|entry| entry == executable)
        })
}

const HOST_VARIABLES: [&str; 12] = [
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
];

/// The Linux desktop session's variables. Only the session sets them, so a
/// login shell's profile files cannot restore them, and without them
/// `xdg-open`, GUI editors, keyring credential helpers and pinentry prompts
/// cannot reach the display or the session bus. They are socket and file
/// paths or plain names, not credentials.
const SESSION_VARIABLES: [&str; 8] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "DESKTOP_SESSION",
];

/// SSH_AUTH_SOCK is kept so `git` over SSH works as it does in the user's own
/// terminal.
pub(super) fn environment(shell: &Path) -> Result<Vec<(&'static str, OsString)>, TerminalError> {
    environment_from(shell, |name| std::env::var_os(name))
}

fn safe_linux_browser(value: OsString) -> Option<OsString> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > ENV_VALUE_BYTES
        || bytes.iter().any(|&byte| byte < 0x20 || byte == 0x7f)
    {
        return None;
    }
    let trimmed = value.to_str()?.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("false")
    {
        return None;
    }
    Some(value)
}

fn environment_from(
    shell: &Path,
    host: impl Fn(&str) -> Option<OsString>,
) -> Result<Vec<(&'static str, OsString)>, TerminalError> {
    let mut entries = vec![
        ("TERM", OsString::from("xterm-256color")),
        ("COLORTERM", OsString::from("truecolor")),
        ("SHELL", shell.as_os_str().to_owned()),
    ];
    let session: &[&'static str] = if cfg!(target_os = "linux") {
        &SESSION_VARIABLES
    } else {
        &[]
    };
    for &name in HOST_VARIABLES.iter().chain(session) {
        if let Some(value) = host(name) {
            if value.as_bytes().contains(&0) || value.len() > ENV_VALUE_BYTES {
                return Err(TerminalError::Backend);
            }
            entries.push((name, value));
        }
    }
    if cfg!(target_os = "linux")
        && let Some(browser) = host("BROWSER").and_then(safe_linux_browser)
    {
        entries.push(("BROWSER", browser));
    }
    // Apps opened from Finder get no locale, which leaves shells unable to
    // show non-ASCII text. A UTF-8 character type fixes that and changes
    // nothing else.
    if !entries
        .iter()
        .any(|(name, _)| matches!(*name, "LANG" | "LC_ALL" | "LC_CTYPE"))
    {
        let utf8 = if cfg!(target_os = "macos") {
            "UTF-8"
        } else {
            "C.UTF-8"
        };
        entries.push(("LC_CTYPE", OsString::from(utf8)));
    }
    let total: usize = entries
        .iter()
        .map(|(name, value)| name.len() + value.len() + 2)
        .sum();
    if total > ENV_TOTAL_BYTES {
        return Err(TerminalError::Backend);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn a_missing_shell_falls_back_and_an_unusable_one_says_why() {
        for unset in [None, Some(OsString::new())] {
            assert!(login_shell_from(unset).unwrap().declared.is_absolute());
        }
        for (declared, fault) in [
            ("bash", ShellFault::NotAFullPath),
            ("/no/such/shell", ShellFault::Missing),
            ("/etc/passwd", ShellFault::NotAProgram),
            ("/bin/ls", ShellFault::NotListed),
        ] {
            let refused = login_shell_from(Some(declared.into())).err();
            assert_eq!(refused, Some(TerminalError::Shell(fault)), "{declared}");
        }
    }

    #[test]
    fn unix_shell_allowlist_and_env_bounds_fail_closed() {
        assert!(listed_shell(
            "# comment\n/bin/sh\n/bin/zsh\n",
            Path::new("/bin/zsh"),
            Path::new("/bin/zsh")
        ));
        assert!(!listed_shell(
            "/bin/sh\n",
            Path::new("/tmp/evil"),
            Path::new("/tmp/evil")
        ));
        let ok = environment_from(Path::new("/bin/sh"), |k| match k {
            "HOME" => Some(OsString::from("/home/u")),
            "XDG_CONFIG_HOME" => Some(OsString::from("/home/u/.config")),
            "XDG_DATA_HOME" => Some(OsString::from("/home/u/.local/share")),
            "XDG_CACHE_HOME" => Some(OsString::from("/home/u/.cache")),
            "DISPLAY" => Some(OsString::from(":0")),
            "DESKTOP_SESSION" => Some(OsString::from("gnome")),
            "BROWSER" => Some(OsString::from("xdg-open")),
            "AWS_SECRET_ACCESS_KEY" => Some(OsString::from("secret")),
            _ => None,
        })
        .unwrap();
        for key in ["TERM", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            assert!(ok.iter().any(|(k, _)| *k == key), "missing {key}");
        }
        if cfg!(target_os = "linux") {
            for key in ["DISPLAY", "DESKTOP_SESSION", "BROWSER"] {
                assert!(ok.iter().any(|(k, _)| *k == key), "missing {key}");
            }
            for rejected in ["true", "false", "", "firefox\nsh"] {
                let env = environment_from(Path::new("/bin/sh"), |k| {
                    (k == "BROWSER").then(|| OsString::from(rejected))
                })
                .unwrap();
                assert!(!env.iter().any(|(k, _)| *k == "BROWSER"), "{rejected:?}");
            }
        }
        assert!(!ok.iter().any(|(k, _)| *k == "AWS_SECRET_ACCESS_KEY"));
        assert!(
            environment_from(Path::new("/bin/sh"), |k| (k == "HOME")
                .then(|| OsString::from_vec(vec![b'a', 0])))
            .is_err()
        );
        assert!(
            environment_from(Path::new("/bin/sh"), |k| (k == "HOME")
                .then(|| OsString::from("x".repeat(ENV_VALUE_BYTES + 1))))
            .is_err()
        );
        assert!(
            environment_from(Path::new("/bin/sh"), |_| Some(OsString::from(
                "x".repeat(3_000)
            )))
            .is_err()
        );
    }
}
