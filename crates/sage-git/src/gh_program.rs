//! The one `gh` Sage starts: for pull requests, and as Git's credential helper.

use std::{
    env::consts::EXE_EXTENSION,
    ffi::OsStr,
    path::{Path, PathBuf},
};

const NAME: &str = "gh";

pub fn find_gh(program: &Path, path_var: Option<&OsStr>, home: Option<&OsStr>) -> PathBuf {
    let fallback_dirs = if cfg!(unix) {
        macos_gh_fallback_dirs(home.map(Path::new))
    } else {
        Vec::new()
    };
    let found = resolve_gh_program_with_fallbacks(program, path_var, &fallback_dirs, |path| {
        path.with_extension(EXE_EXTENSION).is_file()
    });
    if program == Path::new(NAME) {
        found.with_extension(EXE_EXTENSION)
    } else {
        found
    }
}

/// The `gh` in `configured`, if it is the one Sage finds itself and it is not inside `project`.
pub(crate) fn same_gh(configured: &Path, project: &Path) -> Option<PathBuf> {
    let (path_var, home) = (std::env::var_os("PATH"), std::env::var_os("HOME"));
    let gh = find_gh(Path::new(NAME), path_var.as_deref(), home.as_deref());
    let real = gh.canonicalize().ok()?;
    let is_same = configured.is_absolute() && configured.canonicalize().ok()? == real;
    (is_same && !real.starts_with(project.canonicalize().ok()?)).then_some(gh)
}

/// Ordered macOS/Unix fallback directories for locating `gh` from minimal `.app` `PATH`.
pub fn macos_gh_fallback_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = ["/opt/homebrew/bin", "/usr/local/bin"]
        .map(PathBuf::from)
        .to_vec();
    if let Some(h) = home.filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(h.join(".local/bin"));
    }
    dirs.push(PathBuf::from("/opt/local/bin"));
    dirs
}

/// Resolves bare `"gh"` from `path_var`, then `fallback_dirs`; explicit paths pass through.
pub fn resolve_gh_program_with_fallbacks(
    program: &Path,
    path_var: Option<&OsStr>,
    fallback_dirs: &[PathBuf],
    is_file: impl Fn(&Path) -> bool,
) -> PathBuf {
    if program != Path::new(NAME) {
        return program.to_path_buf();
    }
    path_var
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|d| {
            !d.as_os_str().is_empty() && (d.is_absolute() || d.to_string_lossy().starts_with('/'))
        })
        .chain(fallback_dirs.iter().cloned())
        .map(|dir| dir.join(NAME))
        .find(|candidate| is_file(candidate))
        .unwrap_or_else(|| program.to_path_buf())
}
