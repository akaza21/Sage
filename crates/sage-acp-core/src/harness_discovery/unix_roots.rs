//! Cross-platform Unix/macOS install-root and Node/npm fallback discovery helpers.

use std::path::{Path, PathBuf};

const NVM_CAP: usize = 4;
const NVM_SCAN_CAP: usize = 256;
const NVM_ALIAS_MAX_BYTES: u64 = 256;
const HOME_NODE_BINS: &[&str] = &[
    ".volta/bin",
    "Library/Application Support/fnm/aliases/default/bin",
    ".local/share/fnm/aliases/default/bin",
    ".local/share/mise/shims",
    ".asdf/shims",
];
const HOME_NPM_BINS: &[&str] = &[
    ".npm-global/bin",
    "Library/pnpm",
    ".local/share/pnpm",
    ".yarn/bin",
    ".bun/bin",
    ".cargo/bin",
    ".opencode/bin",
];
const HOME_NPM_LIBS: &[&str] = &[
    ".npm-global/lib",
    ".local/lib",
    "Library/pnpm/global/5",
    ".local/share/pnpm/global/5",
    ".bun/install/global",
];

fn read_nvm_alias_target(nvm_dir: &Path) -> Option<String> {
    let mut name = "default".to_owned();
    for _ in 0..4 {
        let path = nvm_dir.join("alias").join(&name);
        if std::fs::metadata(&path).ok()?.len() > NVM_ALIAS_MAX_BYTES {
            return None;
        }
        let target = std::fs::read_to_string(&path).ok()?.trim().to_owned();
        if target.is_empty() || target.contains("..") || Path::new(&target).is_absolute() {
            return None;
        }
        if !nvm_dir.join("alias").join(&target).is_file() {
            return Some(target);
        }
        name = target;
    }
    None
}

pub fn discover_nvm_node_bins(home: &Path) -> Vec<PathBuf> {
    let nvm_dir = home.join(".nvm");
    let Ok(entries) = std::fs::read_dir(nvm_dir.join("versions/node")) else {
        return Vec::new();
    };
    let mut versions: Vec<((u32, u32, u32), String, PathBuf)> = entries
        .take(NVM_SCAN_CAP)
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let mut p = name.strip_prefix('v')?.split('.');
            let key = (
                p.next()?.parse().ok()?,
                p.next()?.parse().ok()?,
                p.next()?.split(['-', '+']).next()?.parse().ok()?,
            );
            let bin = e.path().join("bin");
            bin.is_dir().then_some((key, name, bin))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    if let Some(t) = read_nvm_alias_target(&nvm_dir).filter(|t| t != "node") {
        let tv = t.strip_prefix('v').unwrap_or(&t);
        if let Some(i) = versions.iter().position(|(_, n, _)| {
            let dv = n.strip_prefix('v').unwrap_or(n);
            dv == tv || dv.strip_prefix(tv).is_some_and(|r| r.starts_with('.'))
        }) {
            let preferred = versions.remove(i);
            versions.insert(0, preferred);
        }
    }
    versions
        .into_iter()
        .take(NVM_CAP)
        .map(|(_, _, b)| b)
        .collect()
}

#[cfg(not(windows))]
pub(crate) fn from_environment(
    roots: impl FnOnce(Option<&Path>, Option<&Path>, &[PathBuf]) -> Vec<PathBuf>,
) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let npm_prefix = std::env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from);
    let nvm_bins = home.as_deref().map(discover_nvm_node_bins);
    roots(
        home.as_deref(),
        npm_prefix.as_deref(),
        &nvm_bins.unwrap_or_default(),
    )
}

pub fn unix_known_install_roots(
    home: Option<&Path>,
    npm_prefix: Option<&Path>,
    nvm_bins: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = home.map(|h| h.join(".local/bin")).into_iter().collect();
    out.extend(unix_node_candidate_roots(home, nvm_bins));
    if let Some(p) = npm_prefix.filter(|p| !p.as_os_str().is_empty()) {
        out.insert(3.min(out.len()), p.join("bin"));
    }
    out.extend(
        home.into_iter()
            .flat_map(|h| HOME_NPM_BINS.iter().map(move |r| h.join(r))),
    );
    out
}

pub fn unix_node_candidate_roots(home: Option<&Path>, nvm_bins: &[PathBuf]) -> Vec<PathBuf> {
    ["/opt/homebrew/bin", "/usr/local/bin"]
        .into_iter()
        .map(PathBuf::from)
        .chain(
            home.into_iter()
                .flat_map(|h| HOME_NODE_BINS.iter().map(move |r| h.join(r))),
        )
        .chain(nvm_bins.iter().take(NVM_CAP).cloned())
        .collect()
}

pub fn unix_npm_global_roots(
    home: Option<&Path>,
    npm_prefix: Option<&Path>,
    nvm_bins: &[PathBuf],
) -> Vec<PathBuf> {
    npm_prefix
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("lib"))
        .into_iter()
        .chain(
            home.into_iter()
                .flat_map(|h| HOME_NPM_LIBS.iter().map(move |r| h.join(r))),
        )
        .chain(["/opt/homebrew/lib", "/usr/local/lib"].map(PathBuf::from))
        .chain(
            nvm_bins
                .iter()
                .take(NVM_CAP)
                .filter_map(|b| Some(b.parent()?.join("lib"))),
        )
        .collect()
}
