//! Embedded cross-OS detached swap scripts and install-path helpers
//! (all paths passed via env vars, zero shell interpolation).

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use super::UpdateError;

pub fn current_exe_for_update() -> Result<PathBuf, UpdateError> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if !exe.exists()
        && let Some(clean) = exe.to_str().and_then(|s| s.strip_suffix(" (deleted)"))
    {
        return Ok(PathBuf::from(clean));
    }
    Ok(exe)
}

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

#[cfg(windows)]
pub(super) fn encode_windows_swap_script() -> String {
    use base64::Engine as _;
    let utf16le: Vec<u8> = WINDOWS_SWAP_SCRIPT
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    base64::engine::general_purpose::STANDARD.encode(utf16le)
}

#[cfg(windows)]
pub(super) const WINDOWS_SWAP_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$oldPid = [int]$env:SAGE_SWAP_PID
$target = $env:SAGE_SWAP_TARGET_EXE
$stagedDir = $env:SAGE_SWAP_STAGED_DIR
$binName = $env:SAGE_SWAP_BIN_NAME
$replaceArg = $env:SAGE_SWAP_REPLACE_ARG
$noRelaunch = ($env:SAGE_SWAP_NO_RELAUNCH -eq '1')
$timeoutSec = if ($env:SAGE_SWAP_RETRY_SECS) { [int]$env:SAGE_SWAP_RETRY_SECS } else { 10 }

$deadline = (Get-Date).AddSeconds(60)
while ($oldPid -gt 0 -and (Get-Date) -lt $deadline) {
  if (-not (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) { break }
  Start-Sleep -Milliseconds 100
}

$targetDir = Split-Path -Parent $target
$stagedMain = Join-Path $stagedDir $binName
$prevMain = "$target.prev"
$tempNew = Join-Path $targetDir ".$binName.new.$PID"
$movedPrev = $false
$swappedHelpers = New-Object System.Collections.Generic.List[object]

function Restore-All {
  if (Test-Path -LiteralPath $tempNew) { Remove-Item -LiteralPath $tempNew -Force -ErrorAction SilentlyContinue }
  for ($i = $swappedHelpers.Count - 1; $i -ge 0; $i--) {
    $pair = $swappedHelpers[$i]
    if (Test-Path -LiteralPath $pair.Tmp) { Remove-Item -LiteralPath $pair.Tmp -Force -ErrorAction SilentlyContinue }
    if ($pair.Swapped -and (Test-Path -LiteralPath $pair.Dst)) { Remove-Item -LiteralPath $pair.Dst -Force -ErrorAction SilentlyContinue }
    if ($pair.MovedOrig -and (Test-Path -LiteralPath $pair.Prev)) {
      Move-Item -LiteralPath $pair.Prev -Destination $pair.Dst -Force -ErrorAction SilentlyContinue
    }
  }
  if ($movedPrev -and (Test-Path -LiteralPath $prevMain)) {
    $restoreDeadline = (Get-Date).AddSeconds(3)
    while ((Get-Date) -lt $restoreDeadline) {
      try {
        if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force -ErrorAction Stop }
        Move-Item -LiteralPath $prevMain -Destination $target -Force -ErrorAction Stop
        break
      } catch {
        Start-Sleep -Milliseconds 150
      }
    }
  }
}

try {
  if (Test-Path -LiteralPath $prevMain) { Remove-Item -LiteralPath $prevMain -Force }
  Copy-Item -LiteralPath $stagedMain -Destination $tempNew -Force
  $swapDeadline = (Get-Date).AddSeconds($timeoutSec)
  while ($true) {
    try {
      if (-not $movedPrev -and (Test-Path -LiteralPath $target)) {
        Move-Item -LiteralPath $target -Destination $prevMain -Force
        $movedPrev = $true
      }
      Move-Item -LiteralPath $tempNew -Destination $target -Force
      break
    } catch {
      if ((Get-Date) -ge $swapDeadline) { throw }
      Start-Sleep -Milliseconds 150
    }
  }
  Get-ChildItem -LiteralPath $stagedDir -Filter 'sage-host-*' -File -ErrorAction SilentlyContinue | ForEach-Object {
    $dst = Join-Path $targetDir $_.Name
    $dstPrev = "$dst.prev"
    $dstTmp = Join-Path $targetDir ".$($_.Name).new.$PID"
    $hadOrig = Test-Path -LiteralPath $dst
    $rec = [pscustomobject]@{ Dst = $dst; Prev = $dstPrev; Tmp = $dstTmp; MovedOrig = $false; Swapped = $false }
    $swappedHelpers.Add($rec)
    Copy-Item -LiteralPath $_.FullName -Destination $dstTmp -Force
    if (Test-Path -LiteralPath $dstPrev) { Remove-Item -LiteralPath $dstPrev -Force }
    if ($hadOrig) {
      Move-Item -LiteralPath $dst -Destination $dstPrev -Force
      $rec.MovedOrig = $true
    }
    Move-Item -LiteralPath $dstTmp -Destination $dst -Force
    $rec.Swapped = $true
  }
} catch {
  Restore-All
} finally {
  Remove-Item Env:SAGE_SWAP_* -ErrorAction SilentlyContinue
  if (-not (Test-Path -LiteralPath $target) -and (Test-Path -LiteralPath $prevMain)) {
    Copy-Item -LiteralPath $prevMain -Destination $target -Force -ErrorAction SilentlyContinue
  }
  if (-not $noRelaunch -and (Test-Path -LiteralPath $target)) {
    Start-Process -FilePath $target -ArgumentList $replaceArg -WorkingDirectory $targetDir | Out-Null
  }
}
"#;

#[cfg(unix)]
pub(super) const UNIX_RELAUNCH_SCRIPT: &str = r#"
i=0
while [ "$i" -lt 600 ]; do
  if ! kill -0 "$SAGE_SWAP_PID" 2>/dev/null; then
    break
  fi
  sleep 0.1
  i=$((i + 1))
done
target_exe="$SAGE_SWAP_TARGET_EXE"
replace_arg="$SAGE_SWAP_REPLACE_ARG"
unset SAGE_SWAP_PID SAGE_SWAP_TARGET_EXE SAGE_SWAP_REPLACE_ARG
exec "$target_exe" "$replace_arg"
"#;

#[cfg(target_os = "macos")]
pub(super) const MACOS_SWAP_SCRIPT: &str = r#"
i=0
while [ "$SAGE_SWAP_PID" -gt 0 ] && [ "$i" -lt 600 ]; do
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
moved_prev=0
ok=1
if cp "$staged_main" "$temp_new" && chmod 0755 "$temp_new"; then
  if [ -e "$prev_main" ] && ! rm -f "$prev_main"; then
    ok=0
  fi
  if [ "$ok" -eq 1 ] && [ -e "$SAGE_SWAP_TARGET_EXE" ]; then
    if mv "$SAGE_SWAP_TARGET_EXE" "$prev_main"; then
      moved_prev=1
    else
      ok=0
    fi
  fi
  if [ "$ok" -eq 1 ]; then
    if ! mv "$temp_new" "$SAGE_SWAP_TARGET_EXE"; then
      ok=0
    fi
  fi
else
  ok=0
fi
swapped_helpers=""
if [ "$ok" -eq 1 ]; then
  for helper in "$SAGE_SWAP_STAGED_DIR"/sage-host-*; do
    [ -f "$helper" ] || continue
    base=$(basename "$helper")
    dst="$target_dir/$base"
    tmp="$target_dir/.${base}.new.$$"
    if cp "$helper" "$tmp" && chmod 0755 "$tmp"; then
      if [ -e "${dst}.prev" ] && ! rm -f "${dst}.prev"; then
        rm -f "$tmp"
        ok=0
        break
      fi
      if [ -e "$dst" ] && ! mv "$dst" "${dst}.prev"; then
        rm -f "$tmp"
        ok=0
        break
      fi
      if mv "$tmp" "$dst"; then
        swapped_helpers="$swapped_helpers $base"
      else
        rm -f "$tmp"
        [ -e "${dst}.prev" ] && mv "${dst}.prev" "$dst" || true
        ok=0
        break
      fi
    else
      rm -f "$tmp"
      ok=0
      break
    fi
  done
fi
if [ "$ok" -ne 1 ]; then
  rm -f "$temp_new"
  for base in $swapped_helpers; do
    dst="$target_dir/$base"
    rm -f "$dst"
    [ -e "${dst}.prev" ] && mv "${dst}.prev" "$dst" || true
  done
  if [ "$moved_prev" -eq 1 ] && [ -e "$prev_main" ]; then
    rm -f "$SAGE_SWAP_TARGET_EXE"
    mv "$prev_main" "$SAGE_SWAP_TARGET_EXE" || true
  fi
fi
target_exe="$SAGE_SWAP_TARGET_EXE"
replace_arg="$SAGE_SWAP_REPLACE_ARG"
no_relaunch="${SAGE_SWAP_NO_RELAUNCH:-0}"
unset SAGE_SWAP_PID SAGE_SWAP_TARGET_EXE SAGE_SWAP_STAGED_DIR SAGE_SWAP_BIN_NAME SAGE_SWAP_REPLACE_ARG SAGE_SWAP_NO_RELAUNCH
if [ "$no_relaunch" != "1" ] && [ -x "$target_exe" ]; then
  nohup "$target_exe" "$replace_arg" >/dev/null 2>&1 &
fi
"#;
