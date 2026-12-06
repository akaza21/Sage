use std::{ffi::OsString, path::PathBuf};

use super::HarnessCatalog;

impl HarnessCatalog {
    pub(crate) fn claude_cli_path(&self) -> Option<PathBuf> {
        let discovered = self.discovered("claude-code")?;
        #[cfg(unix)]
        {
            sage_acp_core::harness_discovery::claude_sdk_executable(&discovered.executable)
        }
        #[cfg(not(unix))]
        {
            native_claude_executable(&discovered.executable)
        }
    }

    pub(crate) fn claude_auth_environment(&self) -> Option<Vec<(OsString, OsString)>> {
        if !self.registry.claude_sdk_admission().is_available() {
            return None;
        }
        let mut env = sage_binding_claude::sdk::launch_environment();
        if let Some(config_dir) = self.registry.config_dir("claude-code") {
            env.retain(|(key, _)| key != "CLAUDE_CONFIG_DIR");
            env.push((
                OsString::from("CLAUDE_CONFIG_DIR"),
                OsString::from(config_dir),
            ));
        }
        Some(env)
    }
}

/// The native `claude` executable behind a discovered launcher. On Windows an
/// npm install's `claude.cmd` shim stands for the package's own `claude.exe`,
/// which Sage runs directly.
pub(crate) fn native_claude_executable(executable: &std::path::Path) -> Option<PathBuf> {
    let name = executable.file_name()?.to_str()?;
    if !sage_acp_core::harness_discovery::authentic_harness_file(executable, name) {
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
    let relative = std::path::Path::new("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join("claude.exe");
    sage_acp_core::harness_discovery::authentic_npm_global_descendant(root, &relative)
        .then(|| root.join(relative))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use sage_acp_core::harness_discovery::InstalledHarness;

    #[test]
    fn auth_uses_only_a_valid_native_claude_executable() {
        let root = std::env::temp_dir().join(format!("sage-claude-cli-{}", uuid::Uuid::new_v4()));
        let native = root.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::write(&native, b"fixture").unwrap();
        let shim = root.join("claude.cmd");
        std::fs::write(&shim, b"fixture").unwrap();
        let catalog = HarnessCatalog::default();
        catalog.apply_presence(vec![InstalledHarness {
            id: "claude-code",
            executable: shim,
            version: None,
        }]);
        assert_eq!(catalog.claude_cli_path(), Some(native.clone()));
        std::fs::remove_file(&native).unwrap();
        assert_eq!(catalog.claude_cli_path(), None);
        std::fs::write(&native, b"fixture").unwrap();
        catalog.apply_presence(vec![InstalledHarness {
            id: "claude-code",
            executable: native.clone(),
            version: None,
        }]);
        assert_eq!(catalog.claude_cli_path(), Some(native));
        std::fs::remove_dir_all(root).unwrap();
    }
}
