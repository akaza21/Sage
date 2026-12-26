use sage_acp_core::MessageFields;
use std::path::{Component, Path, PathBuf};

use sage_core::win32_path::windows_reserved_device_name;
use serde_json::Value;

pub(super) fn is_read_only_inspection_permission(value: &Value) -> bool {
    let Some(tool_call) = value.pointer("/params/toolCall") else {
        return false;
    };
    let kind = tool_call.text("kind").map(str::trim).unwrap_or_default();
    if !matches!(kind, "read" | "search" | "think") {
        return false;
    }
    if tool_call.pointer("/_meta/mcpServer").is_some() {
        return false;
    }
    let name = ["/name", "/_meta/toolName", "/_meta/opencode/toolName"]
        .iter()
        .find_map(|path| tool_call.pointer(path))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    !matches!(
        name.as_str(),
        "bash" | "shell" | "exec" | "execute" | "terminal" | "cmd" | "powershell" | "webfetch"
    )
}

pub(super) fn workspace_edit_path(request: &Value, root: &Path) -> Option<PathBuf> {
    let tool = request.pointer("/params/toolCall")?;
    let input = tool.object("rawInput")?;
    let primary = input.text("filepath")?;
    let known = |key: &String| matches!(key.as_str(), "filepath" | "diff");
    if tool.text("kind") != Some("edit") || !input.keys().all(known) || !path_inside(root, primary)
    {
        return None;
    }
    let locations = tool.list("locations")?;
    let only_primary = |location: &Value| {
        location.as_object().is_some_and(|fields| fields.len() == 1)
            && location.text("path") == Some(primary)
    };
    if locations.is_empty() || !locations.iter().all(only_primary) {
        return None;
    }
    if let Some(content) = tool.get("content")
        && !content
            .as_array()?
            .iter()
            .all(|part| part.text("path") == Some(primary))
    {
        return None;
    }
    if let Some(diff) = input.get("diff")
        && !diff_names_only(diff.as_str()?, primary)
    {
        return None;
    }
    Some(primary.into())
}

fn diff_names_only(diff: &str, primary: &str) -> bool {
    let mut lines = diff.lines();
    let mut next = || lines.next().unwrap_or_default();
    let named =
        |path: Option<&str>| path.is_some_and(|path| path == primary || path == "/dev/null");
    next().strip_prefix("Index: ") == Some(primary)
        && next().starts_with("====")
        && named(next().strip_prefix("--- "))
        && named(next().strip_prefix("+++ "))
        && !lines.any(|line| line.starts_with("Index: ") || line.starts_with("diff --git "))
}

pub(super) fn workspace_roots<'a>(primary: &'a Path, additional: &'a [PathBuf]) -> Vec<&'a Path> {
    std::iter::once(primary)
        .chain(additional.iter().map(PathBuf::as_path))
        .collect()
}

pub(super) fn path_inside(root: &Path, candidate: &str) -> bool {
    if candidate.starts_with("\\\\") || candidate.starts_with("//") {
        return false;
    }
    let path = Path::new(candidate);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return false;
    }
    let Some(Component::Normal(filename)) = path.components().next_back() else {
        return false;
    };
    let Some(filename) = filename.to_str() else {
        return false;
    };
    if !admissible_filename(filename) {
        return false;
    }
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_reparse_point(&metadata) => return false,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    match std::fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() || !has_single_hard_link(path, &metadata) => {
            return false;
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    let canonical = if path.exists() {
        path.canonicalize()
    } else {
        path.parent()
            .filter(|parent| std::fs::metadata(parent).is_ok_and(|metadata| metadata.is_dir()))
            .and_then(|parent| parent.canonicalize().ok())
            .map(|parent| parent.join(filename))
            .ok_or(std::io::Error::from(std::io::ErrorKind::NotFound))
    };
    canonical.is_ok_and(|target| target.starts_with(root) && target != root)
}

fn admissible_filename(filename: &str) -> bool {
    !filename.is_empty()
        && !filename.ends_with([' ', '.'])
        && !filename.contains(|c: char| r#"/\:<>"|?*"#.contains(c) || c.is_control())
        && !windows_reserved_device_name(filename)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
fn has_single_hard_link(path: &Path, _metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` owns a live handle and `information` is a valid, writable out-pointer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut information) } == 0 {
        return false;
    }
    information.nNumberOfLinks == 1
}

#[cfg(unix)]
fn has_single_hard_link(_path: &Path, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink() == 1
}
