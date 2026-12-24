use std::{
    ffi::OsStr,
    path::{MAIN_SEPARATOR_STR, Path, PathBuf},
};

use serde_json::Value;

use super::claude::read_json;

const SHIM_BYTES_MAX: u64 = 16 * 1024;
/// Yarn's launcher starts a second one inside its global folder.
const SHIM_DEPTH_MAX: usize = 3;
pub(crate) const BIN_ENTRY_BYTES_MAX: usize = 256;

/// The agent behind a launcher that a package manager made: Volta's own copy instead of its shared
/// launcher, and a native program instead of the `.cmd` file that starts it.
pub(crate) fn installed_program(launcher: PathBuf) -> PathBuf {
    let launcher = volta_program(&launcher).unwrap_or(launcher);
    shim_target(&launcher)
        .filter(|target| has_extension(target, &["exe"]))
        .map_or(launcher, |target| {
            sage_core::win32_path::simplified(&target)
        })
}

fn volta_program(launcher: &Path) -> Option<PathBuf> {
    let tools = launcher.parent()?.parent()?.join("tools");
    let mut name = PathBuf::from(launcher.file_stem()?);
    let installed = read_json(&tools.join("user/bins").join(&name).with_extension("json"))?;
    let package = tools
        .join("image/packages")
        .join(installed.get("package")?.as_str()?);
    if cfg!(windows) {
        name.set_extension("cmd");
    } else {
        name = Path::new("bin").join(name);
    }
    Some(package.join(name)).filter(|program| program.is_file())
}

/// The program or script that a `.cmd` launcher made by npm, pnpm or yarn starts.
pub fn shim_target(launcher: &Path) -> Option<PathBuf> {
    let mut target = launcher.to_path_buf();
    for _ in 0..SHIM_DEPTH_MAX {
        if !has_extension(&target, &["cmd", "bat"]) {
            return (target != launcher).then_some(target);
        }
        let shim = std::fs::File::open(&target).ok()?;
        let shim = sage_core::bounded_read::read_capped(shim, SHIM_BYTES_MAX).ok()??;
        let shim = String::from_utf8(shim).ok()?;
        let directory = sage_core::win32_path::simplified(target.parent()?);
        target = shim
            .split('"')
            .chain(shim.split_whitespace())
            .find_map(|word| started_file(&directory, word))?;
    }
    None
}

fn started_file(directory: &Path, word: &str) -> Option<PathBuf> {
    let beside = ["%~dp0", "%dp0%"]
        .iter()
        .find_map(|prefix| word.strip_prefix(prefix));
    let path = beside
        .map_or(word, |path| path.trim_start_matches(['\\', '/']))
        .replace('\\', MAIN_SEPARATOR_STR);
    let path = directory.join(path);
    let starts = has_extension(&path, &["js", "mjs", "cjs", "exe", "cmd", "bat"])
        && (beside.is_some() || Path::new(word).is_absolute())
        && !path
            .file_stem()
            .is_some_and(|name| name.eq_ignore_ascii_case("node"));
    starts.then(|| path.canonicalize().ok()).flatten()
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|found| {
            extensions
                .iter()
                .any(|known| found.eq_ignore_ascii_case(known))
        })
}

pub(crate) fn bin_entry(manifest: &Value, name: &str) -> Option<PathBuf> {
    let bin = manifest.get("bin")?;
    let target = match bin {
        Value::String(target) => {
            let package = manifest.get("name").and_then(Value::as_str)?;
            let unscoped = package.rsplit('/').next().unwrap_or(package);
            (unscoped == name).then_some(target.as_str())?
        }
        _ => bin.get(name).and_then(Value::as_str)?,
    };
    relative_module(target)
}

fn relative_module(bin: &str) -> Option<PathBuf> {
    let relative = bin.strip_prefix("./").unwrap_or(bin);
    if relative.is_empty() || relative.len() > BIN_ENTRY_BYTES_MAX {
        return None;
    }
    let plain = relative.split('/').all(|component| {
        !matches!(component, "" | "." | "..")
            && component
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    });
    let path = Path::new(relative);
    let module = matches!(
        path.extension().and_then(std::ffi::OsStr::to_str),
        Some("js" | "mjs" | "cjs")
    );
    (plain && module).then(|| path.to_path_buf())
}
