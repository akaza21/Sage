//! Cross-OS atomic swap-and-relaunch helper (Windows PID-wait PowerShell swapper,
//! Linux atomic rename + detached PID-wait relaunch, macOS PID-wait /bin/sh swapper).

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::shell::single_instance::REPLACE_RUNNING_ARG;

use super::{StagedUpdate, UpdateError};

pub fn ensure_install_dir_writable(target_exe: &Path) -> Result<(), UpdateError> {
    let parent = target_exe.parent().ok_or_else(|| {
        UpdateError::ReadOnlyInstall("Cannot determine Sage install directory.".to_owned())
    })?;
    let probe = parent.join(format!(".sage-update-probe-{}", std::process::id()));
    let created = OpenOptions::new().write(true).create_new(true).open(&probe);
    match created {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(err) => Err(UpdateError::ReadOnlyInstall(format!(
            "Sage's install directory ({}) is not writable ({err}). Install the update manually or move Sage to a writable folder.",
            parent.display()
        ))),
    }
}

pub fn swap_files_with_rollback(
    target_exe: &Path,
    staged_dir: &Path,
    binary_name: &str,
) -> Result<Vec<(PathBuf, PathBuf)>, UpdateError> {
    let target_dir = target_exe
        .parent()
        .ok_or_else(|| UpdateError::Io("target executable has no parent directory".into()))?;
    let staged_main = staged_dir.join(binary_name);
    if !staged_main.is_file() {
        return Err(UpdateError::Io(format!(
            "staged binary missing: {}",
            staged_main.display()
        )));
    }
    let mut swapped: Vec<(PathBuf, PathBuf)> = Vec::new();
    let replace_one = |src: &Path,
                       dst: &Path,
                       swapped: &mut Vec<(PathBuf, PathBuf)>|
     -> Result<(), UpdateError> {
        let name = dst.file_name().and_then(|n| n.to_str()).unwrap_or("sage");
        let prev = PathBuf::from(format!("{}.prev", dst.display()));
        let tmp = target_dir.join(format!(".{name}.new.{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        fs::copy(src, &tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        }
        let _ = fs::remove_file(&prev);
        let had_orig = dst.exists();
        if had_orig && let Err(err) = fs::rename(dst, &prev) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
        if let Err(err) = fs::rename(&tmp, dst) {
            let _ = fs::remove_file(&tmp);
            if had_orig {
                let _ = fs::rename(&prev, dst);
            }
            return Err(err.into());
        }
        swapped.push((
            dst.to_path_buf(),
            if had_orig { prev } else { PathBuf::new() },
        ));
        Ok(())
    };

    if let Err(err) = replace_one(&staged_main, target_exe, &mut swapped) {
        rollback_swapped(&swapped);
        return Err(err);
    }
    if let Ok(entries) = fs::read_dir(staged_dir) {
        for entry in entries.flatten() {
            let src = entry.path();
            let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("sage-host-") || !src.is_file() {
                continue;
            }
            if let Err(err) = replace_one(&src, &target_dir.join(name), &mut swapped) {
                rollback_swapped(&swapped);
                return Err(err);
            }
        }
    }
    Ok(swapped)
}

pub(crate) fn rollback_swapped(swapped: &[(PathBuf, PathBuf)]) {
    for (dst, prev) in swapped.iter().rev() {
        let _ = fs::remove_file(dst);
        if !prev.as_os_str().is_empty() && prev.exists() {
            let _ = fs::rename(prev, dst);
        }
    }
}

pub fn spawn_detached_update_swapper(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
) -> Result<(), UpdateError> {
    ensure_install_dir_writable(target_exe)?;
    #[cfg(windows)]
    {
        spawn_windows_swapper(target_exe, staged, current_pid, true)
    }
    #[cfg(target_os = "linux")]
    {
        apply_and_spawn_linux(target_exe, staged, current_pid)
    }
    #[cfg(target_os = "macos")]
    {
        spawn_macos_swapper(target_exe, staged, current_pid, true)
    }
}

#[cfg(windows)]
fn windows_powershell_path() -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = PathBuf::from(root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("powershell.exe")
}

#[cfg(windows)]
fn build_windows_swap_cmd(
    target_exe: &Path,
    staged_dir: &Path,
    binary_name: &str,
    current_pid: u32,
    relaunch: bool,
    retry_secs: Option<u32>,
) -> Command {
    let mut cmd = Command::new(windows_powershell_path());
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-Command",
        super::scripts::WINDOWS_SWAP_SCRIPT,
    ])
    .env("SAGE_SWAP_PID", current_pid.to_string())
    .env("SAGE_SWAP_TARGET_EXE", target_exe)
    .env("SAGE_SWAP_STAGED_DIR", staged_dir)
    .env("SAGE_SWAP_BIN_NAME", binary_name)
    .env("SAGE_SWAP_REPLACE_ARG", REPLACE_RUNNING_ARG)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    if !relaunch {
        cmd.env("SAGE_SWAP_NO_RELAUNCH", "1");
    }
    if let Some(secs) = retry_secs {
        cmd.env("SAGE_SWAP_RETRY_SECS", secs.to_string());
    }
    cmd
}

pub fn relaunch_after_swap_error(target_exe: &Path, current_pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const ERROR_ACCESS_DENIED: i32 = 5;
        let _ = current_pid;
        let build = || {
            let mut cmd = Command::new(target_exe);
            cmd.arg(REPLACE_RUNNING_ARG)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            cmd
        };
        if let Err(err) = build()
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            && err.raw_os_error() == Some(ERROR_ACCESS_DENIED)
        {
            let _ = build().creation_flags(CREATE_NEW_PROCESS_GROUP).spawn();
        }
    }
    #[cfg(unix)]
    {
        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", super::scripts::UNIX_RELAUNCH_SCRIPT])
            .env("SAGE_SWAP_PID", current_pid.to_string())
            .env("SAGE_SWAP_TARGET_EXE", target_exe)
            .env("SAGE_SWAP_REPLACE_ARG", REPLACE_RUNNING_ARG)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach_unix_command(&mut sh);
        if sh.spawn().is_err() {
            let mut direct = Command::new(target_exe);
            direct
                .arg(REPLACE_RUNNING_ARG)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            detach_unix_command(&mut direct);
            let _ = direct.spawn();
        }
    }
}

#[cfg(windows)]
fn spawn_windows_swap_child(
    target_exe: &Path,
    staged_dir: &Path,
    binary_name: &str,
    current_pid: u32,
    relaunch: bool,
    retry_secs: Option<u32>,
) -> Result<std::process::Child, UpdateError> {
    use std::os::windows::process::CommandExt as _;
    // Omit DETACHED_PROCESS: Windows PowerShell 5.1 exits 0 without running -Command when detached from a console.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const ERROR_ACCESS_DENIED: i32 = 5;

    let build = || {
        build_windows_swap_cmd(
            target_exe,
            staged_dir,
            binary_name,
            current_pid,
            relaunch,
            retry_secs,
        )
    };
    match build()
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(child) => Ok(child),
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => Ok(build()
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .spawn()?),
        Err(err) => Err(err.into()),
    }
}

#[cfg(windows)]
fn spawn_windows_swapper(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
    relaunch: bool,
) -> Result<(), UpdateError> {
    let binary_name = staged
        .staged_binary
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sage-gpui.exe");
    let _child = spawn_windows_swap_child(
        target_exe,
        &staged.staged_dir,
        binary_name,
        current_pid,
        relaunch,
        None,
    )?;
    Ok(())
}

#[cfg(windows)]
pub fn run_windows_swap_script_for_test(
    target_exe: &Path,
    staged_dir: &Path,
    binary_name: &str,
    wait_pid: u32,
    relaunch: bool,
    retry_secs: u32,
) -> Result<(), UpdateError> {
    let mut child = spawn_windows_swap_child(
        target_exe,
        staged_dir,
        binary_name,
        wait_pid,
        relaunch,
        Some(retry_secs),
    )?;
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(UpdateError::Io(format!(
            "windows swap script exited with {status}"
        )))
    }
}

#[cfg(unix)]
fn detach_unix_command(cmd: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    // SAFETY: `setsid()` is async-signal-safe and detaches the swapper into its own session.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
}

#[cfg(target_os = "linux")]
fn apply_and_spawn_linux(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
) -> Result<(), UpdateError> {
    let binary_name = staged
        .staged_binary
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sage-gpui");
    let swapped = swap_files_with_rollback(target_exe, &staged.staged_dir, binary_name)?;
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", super::scripts::UNIX_RELAUNCH_SCRIPT])
        .env("SAGE_SWAP_PID", current_pid.to_string())
        .env("SAGE_SWAP_TARGET_EXE", target_exe)
        .env("SAGE_SWAP_REPLACE_ARG", REPLACE_RUNNING_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach_unix_command(&mut cmd);
    if let Err(err) = cmd.spawn() {
        rollback_swapped(&swapped);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn build_macos_swap_cmd(
    target_exe: &Path,
    staged_dir: &Path,
    binary_name: &str,
    wait_pid: u32,
    relaunch: bool,
) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", super::scripts::MACOS_SWAP_SCRIPT])
        .env("SAGE_SWAP_PID", wait_pid.to_string())
        .env("SAGE_SWAP_TARGET_EXE", target_exe)
        .env("SAGE_SWAP_STAGED_DIR", staged_dir)
        .env("SAGE_SWAP_BIN_NAME", binary_name)
        .env("SAGE_SWAP_REPLACE_ARG", REPLACE_RUNNING_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if !relaunch {
        cmd.env("SAGE_SWAP_NO_RELAUNCH", "1");
    }
    cmd
}

#[cfg(target_os = "macos")]
fn spawn_macos_swapper(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
    relaunch: bool,
) -> Result<(), UpdateError> {
    let binary_name = staged
        .staged_binary
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sage-gpui");
    let mut cmd = build_macos_swap_cmd(
        target_exe,
        &staged.staged_dir,
        binary_name,
        current_pid,
        relaunch,
    );
    detach_unix_command(&mut cmd);
    cmd.spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn run_macos_swap_script_for_test(
    target_exe: &Path,
    staged_dir: &Path,
    binary_name: &str,
    wait_pid: u32,
    relaunch: bool,
) -> Result<(), UpdateError> {
    let status =
        build_macos_swap_cmd(target_exe, staged_dir, binary_name, wait_pid, relaunch).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(UpdateError::Io(format!(
            "macos swap script exited with {status}"
        )))
    }
}
