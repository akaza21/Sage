use std::path::{Path, PathBuf};

pub(crate) mod file_types;

use super::{
    io::Deadline,
    placeholder::{self, Placeholder},
};

use file_types::RESERVED_STEMS;
pub(crate) use file_types::{is_dangerous, is_dangerous_mime};

const MAX_NAME_BYTES: usize = 200;
const MAX_EXTENSION_BYTES: usize = 24;
const MAX_SUFFIX: u32 = 99;
const FALLBACK_NAME: &str = "download";

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    Silent(Placeholder),
    Ask {
        file_name: String,
        remember: bool,
        directory: Option<PathBuf>,
    },
}

#[cfg(any(test, feature = "test-support"))]
pub fn plan(
    stored: Option<&Path>,
    suggested: &str,
    mime: Option<&str>,
    taken: impl Fn(&Path) -> bool,
) -> Plan {
    plan_before(stored, suggested, mime, taken, super::io::test_deadline())
}

pub fn plan_before(
    stored: Option<&Path>,
    suggested: &str,
    mime: Option<&str>,
    taken: impl Fn(&Path) -> bool,
    deadline: Deadline,
) -> Plan {
    let file_name = sanitize_file_name(suggested);
    let dangerous = is_dangerous(&file_name) || mime.is_some_and(is_dangerous_mime);
    let Some(folder) = stored.and_then(|path| admit_folder_before(path, deadline)) else {
        return Plan::Ask {
            file_name,
            remember: stored.is_none() || !dangerous,
            directory: None,
        };
    };
    if dangerous {
        return Plan::Ask {
            file_name,
            remember: false,
            directory: Some(folder),
        };
    }
    match unique_destination_before(&folder, &file_name, taken, deadline) {
        Some(reserved) => Plan::Silent(reserved),
        None => Plan::Ask {
            file_name,
            remember: false,
            directory: Some(folder),
        },
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn folder_of_choice(chosen: &Path) -> Option<PathBuf> {
    admit_folder(chosen.parent()?)
}

#[cfg(any(test, feature = "test-support"))]
pub fn admit_folder(path: &Path) -> Option<PathBuf> {
    admit_folder_before(path, super::io::test_deadline())
}

pub fn is_unc_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    (raw.starts_with(r"\\") && !raw.starts_with(r"\\?\"))
        || raw.starts_with("//")
        || raw.to_ascii_lowercase().starts_with(r"\\?\unc\")
}

pub fn default_downloads_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_DOWNLOAD_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
    }
}

pub fn admit_folder_before(path: &Path, deadline: Deadline) -> Option<PathBuf> {
    deadline.check().ok()?;
    if !path.is_absolute() || is_unc_path(path) {
        return None;
    }
    let canonical = sage_core::win32_path::simplified(&std::fs::canonicalize(path).ok()?);
    if is_unc_path(&canonical) {
        return None;
    }
    deadline.check().ok()?;
    if !canonical.is_dir() {
        return None;
    }
    deadline.check().ok()?;
    if !is_writable(&canonical) {
        return None;
    }
    deadline.check().ok()?;
    Some(canonical)
}

#[cfg(windows)]
fn is_writable(folder: &Path) -> bool {
    let probe = folder.join(format!(".sage-write-probe-{}", uuid::Uuid::new_v4()));
    let Ok(placeholder) = placeholder::create(&probe) else {
        return false;
    };
    placeholder.delete_if_empty();
    true
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_writable(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a valid NUL-terminated string that outlives the call.
    let result = unsafe {
        libc::faccessat(
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::W_OK | libc::X_OK,
            libc::AT_EACCESS,
        )
    };
    result == 0
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn is_writable(folder: &Path) -> bool {
    std::fs::metadata(folder).is_ok_and(|metadata| !metadata.permissions().readonly())
}

pub fn sanitize_file_name(suggested: &str) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = base
        .chars()
        .filter(|character| !character.is_control() && !is_format_character(*character))
        .map(|character| {
            if matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                character
            }
        })
        .collect();
    name = name
        .trim_start_matches(' ')
        .trim_end_matches(['.', ' '])
        .to_owned();
    if name.chars().all(|character| character == '.') {
        return FALLBACK_NAME.to_owned();
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    if RESERVED_STEMS.contains(&stem.to_ascii_lowercase().as_str()) {
        name.insert(0, '_');
    }
    bound(name)
}

fn is_format_character(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{061c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

fn bound(name: String) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name;
    }
    let (stem, extension) = split_extension(&name);
    let extension = if extension.len() <= MAX_EXTENSION_BYTES {
        extension
    } else {
        ""
    };
    let mut stem = stem.to_owned();
    let budget = MAX_NAME_BYTES - extension.len();
    while stem.len() > budget {
        stem.pop();
    }
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return FALLBACK_NAME.to_owned();
    }
    format!("{stem}{extension}")
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 => name.split_at(index),
        _ => (name, ""),
    }
}

pub(crate) fn destination_candidates<'a>(
    folder: &'a Path,
    file_name: &'a str,
) -> impl Iterator<Item = PathBuf> + 'a {
    let (stem, extension) = split_extension(file_name);
    (0..=MAX_SUFFIX).map_while(move |attempt| {
        let name = if attempt == 0 {
            file_name.to_owned()
        } else {
            format!("{stem} ({attempt}){extension}")
        };
        let candidate = folder.join(&name);
        (candidate.parent() == Some(folder)
            && candidate.file_name().and_then(|value| value.to_str()) == Some(name.as_str()))
        .then_some(candidate)
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn unique_destination(
    folder: &Path,
    file_name: &str,
    taken: impl Fn(&Path) -> bool,
) -> Option<Placeholder> {
    unique_destination_before(folder, file_name, taken, super::io::test_deadline())
}

pub fn unique_destination_before(
    folder: &Path,
    file_name: &str,
    taken: impl Fn(&Path) -> bool,
    deadline: Deadline,
) -> Option<Placeholder> {
    unique_destination_with(folder, file_name, taken, deadline, placeholder::create)
}

fn unique_destination_with(
    folder: &Path,
    file_name: &str,
    taken: impl Fn(&Path) -> bool,
    deadline: Deadline,
    mut create: impl FnMut(&Path) -> std::io::Result<Placeholder>,
) -> Option<Placeholder> {
    for candidate in destination_candidates(folder, file_name) {
        deadline.check().ok()?;
        if taken(&candidate) {
            continue;
        }
        match create(&candidate) {
            Ok(placeholder) => return Some(placeholder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

#[derive(Debug, Default)]
pub struct Claimed(Vec<String>);

impl Claimed {
    pub fn contains(&self, path: &Path) -> bool {
        let path = path.to_string_lossy().to_lowercase();
        self.0.contains(&path)
    }
}

impl super::DownloadRegistry {
    pub fn claimed(&self) -> Claimed {
        Claimed(
            self.destinations
                .iter()
                .filter(|(id, _)| {
                    self.entries
                        .get(id)
                        .is_some_and(|entry| super::is_active(entry.state))
                })
                .map(|(_, path)| path.to_string_lossy().to_lowercase())
                .collect(),
        )
    }
}
