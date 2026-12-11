use std::path::{Path, PathBuf};

/// The native `claude` executable behind a discovered launcher. On Windows an
/// npm install's `claude.cmd` shim stands for the package's own `claude.exe`,
/// which Sage runs directly.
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
    if name != "claude.cmd" {
        return None;
    }
    let root = executable.parent()?;
    let relative = Path::new("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join("claude.exe");
    sage_acp_core::authentic_npm_global_descendant(root, &relative).then(|| root.join(relative))
}
