//! PowerShell twins of the bootstrap scripts, for a remote computer that runs Windows.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::TransportError;
use crate::bootstrap::{validate_sha256_hex, validate_version_token};

const UPLOAD_LINE_BYTES: usize = 48 * 1024;
const EXIT_MARK: &str = "SAGE_EXIT=";
const START: &str = "$ProgressPreference='SilentlyContinue';$ErrorActionPreference='Stop';\
     try{[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)}catch{};\
     $code=1;try{";
const END: &str = "}catch{[Console]::Error.WriteLine($_.Exception.Message)};\
     [Console]::Out.WriteLine(\"`nSAGE_EXIT=$code\");exit $code";

/// Reads the same in `cmd.exe`, PowerShell and `bash`, whichever of them the computer logs in with.
pub fn powershell_command(script: &str) -> String {
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {}",
        STANDARD.encode(utf16)
    )
}

/// PowerShell reads its input as text, so the file travels as lines of base64.
pub fn as_powershell_input(payload: &[u8]) -> Vec<u8> {
    let mut lines = String::with_capacity(payload.len() / 3 * 4 + payload.len() / 1024 + 8);
    for chunk in payload.chunks(UPLOAD_LINE_BYTES) {
        STANDARD.encode_string(chunk, &mut lines);
        lines.push('\n');
    }
    lines.into_bytes()
}

/// A login shell of PowerShell turns every failed exit code into 1, so the script also prints it.
pub fn reported_exit_code(stdout: &str) -> Option<i32> {
    stdout
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(EXIT_MARK)?.parse().ok())
}

pub fn windows_probe_script(version: &str) -> Result<String, TransportError> {
    validate_version_token(version)?;
    Ok(format!(
        "{START}\
         $arch=$env:PROCESSOR_ARCHITEW6432;if(-not $arch){{$arch=$env:PROCESSOR_ARCHITECTURE}};\
         $bin=Join-Path $env:USERPROFILE '.sage\\bin\\sage-host-{version}.exe';\
         $shell=(Get-ItemProperty 'HKLM:\\SOFTWARE\\OpenSSH' -ErrorAction SilentlyContinue).DefaultShell;\
         if($shell -match 'powershell|pwsh'){{$run=\"& '\"+$bin.Replace(\"'\",\"''\")+\"'\"}}\
         else{{$run='\"'+$bin+'\"'}};\
         $out=@('','Windows_NT',$arch,\"BIN=$run\");\
         if(Test-Path -LiteralPath $bin){{\
           $ErrorActionPreference='Continue';\
           $out+=\"VER=$(& $bin --version 2>$null)\";\
           $out+=\"SUM=$((Get-FileHash -LiteralPath $bin -Algorithm SHA256).Hash.ToLowerInvariant())\";\
           & $bin --make-way 2>$null|Out-Null;$out+=\"WAY=$LASTEXITCODE\"\
         }}else{{$out+='VER='}};\
         [Console]::Out.WriteLine($out -join \"`n\");$code=0\
         {END}"
    ))
}

pub fn windows_install_script(
    version: &str,
    expected_sha256_hex: &str,
) -> Result<String, TransportError> {
    validate_version_token(version)?;
    validate_sha256_hex(expected_sha256_hex).map_err(TransportError::Connect)?;
    let hex = expected_sha256_hex.to_ascii_uppercase();
    Ok(format!(
        "{START}\
         $dir=Join-Path $env:USERPROFILE '.sage\\bin';[void](New-Item -ItemType Directory -Force $dir);\
         $bin=Join-Path $dir 'sage-host-{version}.exe';\
         Get-ChildItem -LiteralPath $dir -Filter '.sage-host.old.*'|Remove-Item -Force -ErrorAction SilentlyContinue;\
         $tmp=Join-Path $dir \".sage-host.tmp.$PID.exe\";\
         try{{\
           $file=[IO.File]::Create($tmp);\
           try{{foreach($line in $input){{$part=[Convert]::FromBase64String($line);$file.Write($part,0,$part.Length)}}}}\
           finally{{$file.Dispose()}};\
           if((Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash -ne '{hex}'){{$code=42}}\
           else{{\
             $there=Test-Path -LiteralPath $bin;$way=@('--make-way');if($there){{$way+='--new-build'}};\
             $ErrorActionPreference='Continue';& $tmp @way 2>$null|Out-Null;$code=$LASTEXITCODE;\
             $ErrorActionPreference='Stop';\
             if($code -eq 0){{\
               if($there){{Move-Item -LiteralPath $bin (Join-Path $dir \".sage-host.old.$PID.exe\")}};\
               Move-Item -LiteralPath $tmp $bin\
             }}\
           }}\
         }}finally{{Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue}}\
         {END}"
    ))
}
