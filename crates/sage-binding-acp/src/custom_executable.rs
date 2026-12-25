use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutableRefusal {
    NotNative,
    Missing,
    Link {
        target: Option<PathBuf>,
    },
    NotAFile,
    #[cfg(unix)]
    NotExecutable,
    Unusable,
}

impl ExecutableRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::NotNative => "The executable must be a native .exe file. Scripts and shims such as .cmd, .bat or .com files run through a shell, so Sage does not launch them. An npm shim usually starts node with a script: choose the agent's own .exe, or install a native build of the agent.".into(),
            Self::Missing => "The executable does not exist.".into(),
            Self::Link { target: Some(target) } => format!(
                "The executable is a link. Sage launches only the file itself: use {} instead.",
                target.display()
            ),
            Self::Link { target: None } => {
                "The executable is a link whose target could not be read. Choose the file it points to.".into()
            }
            Self::NotAFile => "The executable is not a file.".into(),
            #[cfg(unix)]
            Self::NotExecutable => {
                "The file is not executable. Mark it executable (chmod +x) or choose the agent's binary.".into()
            }
            Self::Unusable => "The executable must sit in a folder on a local drive, on a path without links.".into(),
        }
    }
}

pub(crate) fn native_executable_name(path: &Path, windows: bool) -> bool {
    !windows
        || path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

pub fn check_custom_executable(path: &Path) -> Result<std::fs::Metadata, ExecutableRefusal> {
    if !native_executable_name(path, cfg!(windows)) {
        return Err(ExecutableRefusal::NotNative);
    }
    let metadata = path
        .symlink_metadata()
        .map_err(|_| ExecutableRefusal::Missing)?;
    if metadata.file_type().is_symlink() {
        return Err(ExecutableRefusal::Link {
            target: std::fs::canonicalize(path).ok(),
        });
    }
    if !metadata.is_file() {
        return Err(ExecutableRefusal::NotAFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(ExecutableRefusal::NotExecutable);
        }
    }
    if !sage_acp_core::authentic_regular_file(path) {
        return Err(ExecutableRefusal::Unusable);
    }
    Ok(metadata)
}

#[cfg(any(test, feature = "test-support"))]
pub fn write_test_executable(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("mark executable");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_test_support::temp_dir::TestTempDir;

    #[test]
    fn windows_admits_only_a_native_exe_in_any_letter_case() {
        for (path, windows, admitted) in [
            (r"C:\agents\AGENT.Exe", true, true),
            (r"C:\npm\agent.CMD", true, false),
            (r"C:\npm\agent.bat", true, false),
            (r"C:\npm\agent", true, false),
            (r"C:\npm\agent.exe.cmd", true, false),
            ("/opt/agents/agent", false, true),
        ] {
            assert_eq!(
                native_executable_name(Path::new(path), windows),
                admitted,
                "{path}"
            );
        }
    }

    #[test]
    fn a_missing_path_or_a_directory_is_refused_with_its_reason() {
        let root = TestTempDir::new_canonical("sage-custom-exe-shape");
        let path = root.join(if cfg!(windows) { "agent.exe" } else { "agent" });
        let refusal = || check_custom_executable(&path).err();
        assert_eq!(refusal(), Some(ExecutableRefusal::Missing));
        std::fs::create_dir(&path).unwrap();
        assert_eq!(refusal(), Some(ExecutableRefusal::NotAFile));
        std::fs::remove_dir(&path).unwrap();
        write_test_executable(&path, b"agent");
        assert_eq!(refusal(), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_batch_file_is_refused_before_it_could_reach_cmd() {
        let root = TestTempDir::new_canonical("sage-custom-exe-batch");
        let path = root.join("agent.cmd");
        std::fs::write(&path, b"@echo off").unwrap();
        assert_eq!(
            check_custom_executable(&path).err(),
            Some(ExecutableRefusal::NotNative)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_or_a_file_without_execute_permission_is_refused() {
        let root = TestTempDir::new_canonical("sage-custom-exe-link");
        let target = root.join("agent");
        std::fs::write(&target, b"agent").unwrap();
        assert_eq!(
            check_custom_executable(&target).err(),
            Some(ExecutableRefusal::NotExecutable)
        );
        write_test_executable(&target, b"agent");
        let link = root.join("agent-link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            check_custom_executable(&link).err(),
            Some(ExecutableRefusal::Link {
                target: Some(target)
            })
        );
    }
}
