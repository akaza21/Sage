use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::launch_profile::{LaunchProfile, normalize_without_creating};
use sage_acp_core::fixture_selection::require_plain_directory;

/// Strips the Windows verbatim disk prefix (`\\?\C:\...`) so WebView2 /
/// Chromium receives a standard Win32 path. Chromium's `Network\Cookies`
/// SQLite store and LevelDB `LOCK` files fail silently when `--user-data-dir`
/// starts with `\\?\`, causing cookies to live only in memory and vanish when
/// the browser process exits.
pub(crate) fn win32_webview_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(text) = path.to_str()
            && let Some(stripped) = text.strip_prefix(r"\\?\")
        {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

pub(super) fn browser_profile_dir(
    profile: &LaunchProfile,
    ui_webview_dir: PathBuf,
    active_project_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    let ui_dir = normalize_without_creating(&ui_webview_dir).map_err(|error| error.to_string())?;
    let profile_dir = match profile {
        LaunchProfile::Normal { .. } => ui_dir
            .parent()
            .ok_or("browser profile parent is unavailable")?
            .join("ai.sage.desktop.browser"),
        LaunchProfile::Disposable { webview_dir, .. } => webview_dir
            .parent()
            .ok_or("browser profile parent is unavailable")?
            .join("browser"),
    };
    let profile_dir =
        normalize_without_creating(&profile_dir).map_err(|error| error.to_string())?;
    let durable_dir =
        normalize_without_creating(profile.durable_dir()).map_err(|error| error.to_string())?;
    if profile_dir.starts_with(&ui_dir)
        || ui_dir.starts_with(&profile_dir)
        || profile_dir.starts_with(&durable_dir)
        || durable_dir.starts_with(&profile_dir)
    {
        return Err("browser profile overlaps Sage storage".into());
    }
    let project_roots = active_project_roots
        .iter()
        .map(PathBuf::as_path)
        .chain(profile.project_root())
        .collect::<Vec<_>>();
    validate_project_roots(&profile_dir, &project_roots)?;
    fs::create_dir_all(&profile_dir).map_err(|error| error.to_string())?;
    require_plain_directory(&profile_dir).map_err(|error| error.to_string())?;
    if profile_dir
        .canonicalize()
        .map_err(|error| error.to_string())?
        != profile_dir
    {
        return Err("browser profile directory changed during admission".into());
    }
    Ok(win32_webview_path(&profile_dir))
}

pub(super) fn validate_project_roots(profile_dir: &Path, roots: &[&Path]) -> Result<(), String> {
    let profile_dir = normalize_without_creating(profile_dir).map_err(|error| error.to_string())?;
    for root in roots {
        let root = normalize_without_creating(root).map_err(|error| error.to_string())?;
        if profile_dir.starts_with(&root) || root.starts_with(&profile_dir) {
            return Err("browser profile overlaps project storage".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_profile_dir_strips_windows_verbatim_prefix_for_webview2() {
        let root =
            std::env::temp_dir().join(format!("sage-browser-win32-path-{}", uuid::Uuid::new_v4()));
        let ui = root.join("ui");
        let durable = root.join("durable");
        fs::create_dir_all(&ui).unwrap();
        fs::create_dir_all(&durable).unwrap();
        let profile = LaunchProfile::Normal {
            durable_dir: durable,
        };
        let resolved = browser_profile_dir(&profile, ui, &[]).unwrap();
        let text = resolved.to_string_lossy();
        assert!(
            !text.starts_with(r"\\?\"),
            "WebView2 data directory must never carry a verbatim prefix: {text}"
        );
        assert!(resolved.is_dir());
        assert!(validate_project_roots(&resolved, &[root.as_path()]).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn win32_webview_path_strips_only_verbatim_disk_prefix() {
        assert_eq!(
            win32_webview_path(Path::new(
                r"\\?\C:\Users\Alice\AppData\Local\ai.sage.desktop.browser"
            )),
            PathBuf::from(r"C:\Users\Alice\AppData\Local\ai.sage.desktop.browser")
        );
        assert_eq!(
            win32_webview_path(Path::new(
                r"C:\Users\Alice\AppData\Local\ai.sage.desktop.browser"
            )),
            PathBuf::from(r"C:\Users\Alice\AppData\Local\ai.sage.desktop.browser")
        );
        assert_eq!(
            win32_webview_path(Path::new(r"\\?\UNC\server\share\profile")),
            PathBuf::from(r"\\?\UNC\server\share\profile")
        );
    }
}
