//! Cross-OS atomic swap-and-relaunch helper (Windows PID-wait PowerShell swapper,
//! Linux atomic rename + detached spawn, macOS PID-wait /bin/sh swapper).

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
) -> Result<(), UpdateError> {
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
    let prev_main = PathBuf::from(format!("{}.prev", target_exe.display()));
    let _ = fs::remove_file(&prev_main);
    let temp_new = target_dir.join(format!(".{binary_name}.new.{}", std::process::id()));
    let _ = fs::remove_file(&temp_new);
    fs::copy(&staged_main, &temp_new)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&temp_new, fs::Permissions::from_mode(0o755))?;
    }

    let backed_up = if target_exe.exists() {
        fs::rename(target_exe, &prev_main).is_ok()
    } else {
        false
    };
    if let Err(err) = fs::rename(&temp_new, target_exe) {
        let _ = fs::remove_file(&temp_new);
        if backed_up {
            let _ = fs::rename(&prev_main, target_exe);
        }
        return Err(err.into());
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
            let dst = target_dir.join(name);
            let dst_prev = PathBuf::from(format!("{}.prev", dst.display()));
            let dst_tmp = target_dir.join(format!(".{name}.new.{}", std::process::id()));
            if fs::copy(&src, &dst_tmp).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    let _ = fs::set_permissions(&dst_tmp, fs::Permissions::from_mode(0o755));
                }
                let _ = fs::remove_file(&dst_prev);
                let _ = fs::rename(&dst, &dst_prev);
                if fs::rename(&dst_tmp, &dst).is_err() {
                    let _ = fs::remove_file(&dst_tmp);
                    let _ = fs::rename(&dst_prev, &dst);
                }
            }
        }
    }
    Ok(())
}

pub fn spawn_detached_update_swapper(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
) -> Result<(), UpdateError> {
    ensure_install_dir_writable(target_exe)?;
    #[cfg(windows)]
    {
        spawn_windows_swapper(target_exe, staged, current_pid)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = current_pid;
        apply_and_spawn_linux(target_exe, staged)
    }
    #[cfg(target_os = "macos")]
    {
        spawn_macos_swapper(target_exe, staged, current_pid)
    }
}

#[cfg(windows)]
const WINDOWS_SWAP_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$oldPid = [int]$env:SAGE_SWAP_PID
$target = $env:SAGE_SWAP_TARGET_EXE
$stagedDir = $env:SAGE_SWAP_STAGED_DIR
$binName = $env:SAGE_SWAP_BIN_NAME
$replaceArg = $env:SAGE_SWAP_REPLACE_ARG
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline) {
  if (-not (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) { break }
  Start-Sleep -Milliseconds 100
}
$targetDir = Split-Path -Parent $target
$stagedMain = Join-Path $stagedDir $binName
$prevMain = "$target.prev"
$tempNew = Join-Path $targetDir ".$binName.new.$PID"
Copy-Item -LiteralPath $stagedMain -Destination $tempNew -Force
$movedPrev = $false
$swapDeadline = (Get-Date).AddSeconds(10)
while ($true) {
  try {
    if (Test-Path -LiteralPath $prevMain) { Remove-Item -LiteralPath $prevMain -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $target) {
      Move-Item -LiteralPath $target -Destination $prevMain -Force
      $movedPrev = $true
    }
    Move-Item -LiteralPath $tempNew -Destination $target -Force
    break
  } catch {
    if ((Get-Date) -ge $swapDeadline) {
      if (Test-Path -LiteralPath $tempNew) { Remove-Item -LiteralPath $tempNew -Force -ErrorAction SilentlyContinue }
      if ($movedPrev -and (Test-Path -LiteralPath $prevMain) -and -not (Test-Path -LiteralPath $target)) {
        Move-Item -LiteralPath $prevMain -Destination $target -Force -ErrorAction SilentlyContinue
      }
      exit 1
    }
    Start-Sleep -Milliseconds 150
  }
}
Get-ChildItem -LiteralPath $stagedDir -Filter 'sage-host-*' -File -ErrorAction SilentlyContinue | ForEach-Object {
  $dst = Join-Path $targetDir $_.Name
  $dstPrev = "$dst.prev"
  $dstTmp = Join-Path $targetDir ".$($_.Name).new.$PID"
  try {
    Copy-Item -LiteralPath $_.FullName -Destination $dstTmp -Force
    if (Test-Path -LiteralPath $dstPrev) { Remove-Item -LiteralPath $dstPrev -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $dst) { Move-Item -LiteralPath $dst -Destination $dstPrev -Force }
    Move-Item -LiteralPath $dstTmp -Destination $dst -Force
  } catch {
    Remove-Item -LiteralPath $dstTmp -Force -ErrorAction SilentlyContinue
    if ((Test-Path -LiteralPath $dstPrev) -and -not (Test-Path -LiteralPath $dst)) {
      Move-Item -LiteralPath $dstPrev -Destination $dst -Force -ErrorAction SilentlyContinue
    }
  }
}
Remove-Item Env:SAGE_SWAP_* -ErrorAction SilentlyContinue
Start-Process -FilePath $target -ArgumentList $replaceArg -WorkingDirectory $targetDir | Out-Null
"#;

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
fn spawn_windows_swapper(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
) -> Result<(), UpdateError> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let binary_name = staged
        .staged_binary
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sage-gpui.exe");
    let mut cmd = Command::new(windows_powershell_path());
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-Command",
        WINDOWS_SWAP_SCRIPT,
    ])
    .env("SAGE_SWAP_PID", current_pid.to_string())
    .env("SAGE_SWAP_TARGET_EXE", target_exe)
    .env("SAGE_SWAP_STAGED_DIR", &staged.staged_dir)
    .env("SAGE_SWAP_BIN_NAME", binary_name)
    .env("SAGE_SWAP_REPLACE_ARG", REPLACE_RUNNING_ARG)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn()?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_and_spawn_linux(target_exe: &Path, staged: &StagedUpdate) -> Result<(), UpdateError> {
    let binary_name = staged
        .staged_binary
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sage-gpui");
    swap_files_with_rollback(target_exe, &staged.staged_dir, binary_name)?;
    let mut cmd = Command::new(target_exe);
    cmd.arg(REPLACE_RUNNING_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
const MACOS_SWAP_SCRIPT: &str = r#"
set -eu
i=0
while [ "$i" -lt 600 ]; do
  if ! kill -0 "$SAGE_SWAP_PID" 2>/dev/null; then
    break
  fi
  sleep 0.1
  i=$((i + 1))
done
target_dir=$(dirname "$SAGE_SWAP_TARGET_EXE")
staged_main="$SAGE_SWAP_STAGED_DIR/$SAGE_SWAP_BIN_NAME"
prev_main="${SAGE_SWAP_TARGET_EXE}.prev"
temp_new="$target_dir/.${SAGE_SWAP_BIN_NAME}.new.$$"
cp "$staged_main" "$temp_new"
chmod 0755 "$temp_new"
rm -f "$prev_main"
moved_prev=0
if [ -e "$SAGE_SWAP_TARGET_EXE" ]; then
  mv "$SAGE_SWAP_TARGET_EXE" "$prev_main"
  moved_prev=1
fi
if ! mv "$temp_new" "$SAGE_SWAP_TARGET_EXE"; then
  rm -f "$temp_new"
  if [ "$moved_prev" -eq 1 ] && [ -e "$prev_main" ]; then
    mv "$prev_main" "$SAGE_SWAP_TARGET_EXE" || true
  fi
  exit 1
fi
for helper in "$SAGE_SWAP_STAGED_DIR"/sage-host-*; do
  [ -f "$helper" ] || continue
  base=$(basename "$helper")
  dst="$target_dir/$base"
  tmp="$target_dir/.${base}.new.$$"
  if cp "$helper" "$tmp" && chmod 0755 "$tmp"; then
    rm -f "${dst}.prev"
    [ -e "$dst" ] && mv "$dst" "${dst}.prev" || true
    if ! mv "$tmp" "$dst"; then
      rm -f "$tmp"
      [ -e "${dst}.prev" ] && mv "${dst}.prev" "$dst" || true
    fi
  fi
done
target_exe="$SAGE_SWAP_TARGET_EXE"
replace_arg="$SAGE_SWAP_REPLACE_ARG"
unset SAGE_SWAP_PID SAGE_SWAP_TARGET_EXE SAGE_SWAP_STAGED_DIR SAGE_SWAP_BIN_NAME SAGE_SWAP_REPLACE_ARG
nohup "$target_exe" "$replace_arg" >/dev/null 2>&1 &
"#;

#[cfg(target_os = "macos")]
fn spawn_macos_swapper(
    target_exe: &Path,
    staged: &StagedUpdate,
    current_pid: u32,
) -> Result<(), UpdateError> {
    let binary_name = staged
        .staged_binary
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sage-gpui");
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", MACOS_SWAP_SCRIPT])
        .env("SAGE_SWAP_PID", current_pid.to_string())
        .env("SAGE_SWAP_TARGET_EXE", target_exe)
        .env("SAGE_SWAP_STAGED_DIR", &staged.staged_dir)
        .env("SAGE_SWAP_BIN_NAME", binary_name)
        .env("SAGE_SWAP_REPLACE_ARG", REPLACE_RUNNING_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()?;
    Ok(())
}
