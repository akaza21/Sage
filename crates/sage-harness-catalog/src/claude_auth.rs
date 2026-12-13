use std::path::{Path, PathBuf};

#[cfg(windows)]
const SHIM_READ_BYTES_MAX: u64 = 8 * 1024;

/// The executable behind a discovered Claude launcher. On Windows an npm/pnpm/
/// Scoop/Volta `.cmd`/`.bat` shim resolves to the package's native `claude.exe`
/// when present, or admits a verified npm/pnpm JS shim when backed by a valid
/// `@anthropic-ai/claude-code` package.
pub fn native_claude_executable(executable: &Path) -> Option<PathBuf> {
    let name = executable.file_name()?.to_str()?;
    if !sage_acp_core::authentic_harness_file(executable, name) {
        return None;
    }
    if !cfg!(windows)
        || executable
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Some(executable.to_owned());
    }
    if !(name.eq_ignore_ascii_case("claude.cmd") || name.eq_ignore_ascii_case("claude.bat")) {
        return None;
    }
    #[cfg(windows)]
    {
        resolve_windows_claude_shim(executable)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn resolve_windows_claude_shim(executable: &Path) -> Option<PathBuf> {
    let root = executable.parent()?;
    let native_relative = Path::new("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join("claude.exe");
    if sage_acp_core::authentic_npm_global_descendant(root, &native_relative) {
        return Some(root.join(native_relative));
    }
    if let Some(target_exe) = shim_referenced_native_exe(executable, root) {
        return Some(target_exe);
    }
    if has_verified_claude_npm_manifest(root) || shim_references_claude_js(executable, root) {
        return Some(executable.to_owned());
    }
    None
}

#[cfg(windows)]
fn has_verified_claude_npm_manifest(root: &Path) -> bool {
    let manifest_rel = Path::new("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("package.json");
    if !sage_acp_core::authentic_npm_global_descendant(root, &manifest_rel) {
        return false;
    }
    let Ok(file) = std::fs::File::open(root.join(&manifest_rel)) else {
        return false;
    };
    let Ok(Some(bytes)) = sage_core::bounded_read::read_capped(file, 64 * 1024) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    sage_acp_core::npm_package_bin_from_manifest(
        root,
        "@anthropic-ai/claude-code",
        "claude",
        &manifest,
    )
    .is_some()
}

#[cfg(windows)]
fn read_shim_text(executable: &Path) -> Option<String> {
    let file = std::fs::File::open(executable).ok()?;
    let bytes = sage_core::bounded_read::read_capped(file, SHIM_READ_BYTES_MAX)
        .ok()
        .flatten()?;
    String::from_utf8(bytes).ok()
}

#[cfg(windows)]
fn shim_referenced_native_exe(executable: &Path, root: &Path) -> Option<PathBuf> {
    let text = read_shim_text(executable)?;
    for token in extract_shim_path_tokens(&text, root) {
        let is_claude_exe = token
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("claude.exe"));
        if is_claude_exe && sage_acp_core::authentic_regular_file(&token) {
            return token.canonicalize().ok();
        }
    }
    None
}

#[cfg(windows)]
fn shim_references_claude_js(executable: &Path, root: &Path) -> bool {
    let Some(text) = read_shim_text(executable) else {
        return false;
    };
    extract_shim_path_tokens(&text, root)
        .into_iter()
        .any(|token| {
            let lower = token.to_string_lossy().to_ascii_lowercase();
            let is_js = token
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "js" | "mjs" | "cjs"));
            is_js && lower.contains("claude-code") && sage_acp_core::authentic_regular_file(&token)
        })
}

#[cfg(windows)]
fn extract_shim_path_tokens(text: &str, root: &Path) -> Vec<PathBuf> {
    let root_str = root.to_string_lossy();
    let root_trimmed = root_str.trim_end_matches(['\\', '/']);
    let mut out = Vec::new();
    for segment in text.split('"') {
        for piece in segment.split_whitespace() {
            let trimmed = piece.trim_matches(|c| matches!(c, '\'' | '"' | ';' | ','));
            if trimmed.is_empty() {
                continue;
            }
            let expanded = trimmed
                .replace("%~dp0", &format!("{root_trimmed}\\"))
                .replace("%dp0%", root_trimmed)
                .replace("%_prog%", "");
            let normalized = expanded.replace('/', "\\");
            let candidate = PathBuf::from(normalized);
            if candidate.is_absolute() {
                out.push(candidate);
            }
        }
        let expanded = segment
            .trim()
            .replace("%~dp0", &format!("{root_trimmed}\\"))
            .replace("%dp0%", root_trimmed);
        let candidate = PathBuf::from(expanded.replace('/', "\\"));
        if candidate.is_absolute() && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}
