//! Cross-platform Unix/macOS install-root and Node/npm fallback discovery helpers.

#![cfg_attr(
    all(windows, not(test)),
    expect(
        dead_code,
        reason = "compiled on Windows for cross-platform macOS tests"
    )
)]

use std::path::{Path, PathBuf};

use super::InstallLayout;

const NVM_CAP: usize = 4;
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
    ".bun/bin",
    ".cargo/bin",
    ".opencode/bin",
];

pub(crate) fn discover_nvm_node_bins(home: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) else {
        return Vec::new();
    };
    let mut versions: Vec<((u32, u32, u32), PathBuf)> = entries
        .take(32)
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let mut p = name.to_str()?.strip_prefix('v')?.split('.');
            let key = (
                p.next()?.parse().ok()?,
                p.next()?.parse().ok()?,
                p.next()?.split(['-', '+']).next()?.parse().ok()?,
            );
            let bin = e.path().join("bin");
            bin.is_dir().then_some((key, bin))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    versions.into_iter().map(|(_, bin)| bin).collect()
}

pub(crate) fn unix_known_install_roots(
    layout: InstallLayout,
    home: Option<&Path>,
    npm_prefix: Option<&Path>,
    nvm_bins: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = home.map(|h| h.join(".local/bin")).into_iter().collect();
    if matches!(
        layout,
        InstallLayout::Antigravity | InstallLayout::CursorAgent
    ) {
        out.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        return out;
    }
    out.extend(unix_node_candidate_roots(home, nvm_bins));
    if let Some(p) = npm_prefix.filter(|p| !p.as_os_str().is_empty()) {
        out.insert(3.min(out.len()), p.join("bin"));
    }
    if let Some(h) = home {
        out.extend(HOME_NPM_BINS.iter().map(|r| h.join(r)));
    }
    out
}

pub(crate) fn unix_node_candidate_roots(home: Option<&Path>, nvm_bins: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin"]
        .map(PathBuf::from)
        .into();
    if let Some(h) = home {
        out.extend(HOME_NODE_BINS.iter().map(|r| h.join(r)));
    }
    out.extend(nvm_bins.iter().take(NVM_CAP).cloned());
    out
}

pub(crate) fn unix_npm_global_roots(
    home: Option<&Path>,
    npm_prefix: Option<&Path>,
    nvm_bins: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = npm_prefix.filter(|p| !p.as_os_str().is_empty()) {
        out.push(p.join("lib"));
    }
    if let Some(h) = home {
        for r in [
            ".npm-global/lib",
            ".local/lib",
            "Library/pnpm/global/5",
            ".bun/install/global",
        ] {
            out.push(h.join(r));
        }
    }
    out.extend(["/opt/homebrew/lib", "/usr/local/lib"].map(PathBuf::from));
    for b in nvm_bins.iter().take(NVM_CAP) {
        if let Some(d) = b.parent() {
            out.push(d.join("lib"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_app_bundle_install_and_node_roots_cover_homebrew_nvm_volta_bun_cargo() {
        let tmp = std::env::temp_dir().join(format!("sage-nvm-{}", uuid::Uuid::new_v4()));
        let v18 = tmp.join(".nvm/versions/node/v18.20.1/bin");
        let v22 = tmp.join(".nvm/versions/node/v22.14.0/bin");
        std::fs::create_dir_all(&v18).unwrap();
        std::fs::create_dir_all(&v22).unwrap();
        let nvm = discover_nvm_node_bins(&tmp);
        assert_eq!(nvm, vec![v22.clone(), v18]);

        let h = Path::new("/Users/tester");
        let roots = unix_known_install_roots(
            InstallLayout::NpmGlobal,
            Some(h),
            Some(Path::new("/opt/npm")),
            &nvm,
        );
        let rels = [
            ".local/bin",
            ".npm-global/bin",
            "Library/pnpm",
            ".volta/bin",
            ".bun/bin",
            ".cargo/bin",
        ];
        assert!(rels.iter().all(|r| roots.contains(&h.join(r))));
        assert!(
            ["/opt/homebrew/bin", "/usr/local/bin", "/opt/npm/bin"]
                .iter()
                .all(|p| roots.contains(&PathBuf::from(p)))
        );
        assert!(roots.contains(&v22));
        let cur = unix_known_install_roots(InstallLayout::CursorAgent, Some(h), None, &[]);
        assert!(cur.contains(&h.join(".local/bin")));
        assert_eq!(
            unix_node_candidate_roots(Some(h), &nvm)[0],
            PathBuf::from("/opt/homebrew/bin")
        );
        let libs = unix_npm_global_roots(Some(h), None, &nvm);
        assert!(libs.contains(&v22.parent().unwrap().join("lib")));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
