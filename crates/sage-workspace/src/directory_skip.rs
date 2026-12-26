use std::ffi::OsStr;

const SKIP_DIRECTORY_NAMES: &[&str] = &[".git", "node_modules"];
pub const EXTRA_IGNORED_WATCH_DIRS: &[&str] = &[
    "target",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".venv",
    "__pycache__",
];

pub fn skip_workspace_directory_name(name: &OsStr) -> bool {
    SKIP_DIRECTORY_NAMES
        .iter()
        .any(|skip| directory_names_match(name, skip))
}

pub fn is_fast_collapse_watch_dir(name: &OsStr) -> bool {
    EXTRA_IGNORED_WATCH_DIRS
        .iter()
        .any(|skip| directory_names_match(name, skip))
}

/// Write admission folds case on every platform: macOS and Windows volumes are
/// usually case-insensitive, so `.GIT` can still name the repository metadata.
pub fn protected_workspace_name(name: &str) -> bool {
    SKIP_DIRECTORY_NAMES
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(skip))
}

fn directory_names_match(name: &OsStr, expected: &str) -> bool {
    if cfg!(windows) {
        name.to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(expected))
    } else {
        name == OsStr::new(expected)
    }
}
