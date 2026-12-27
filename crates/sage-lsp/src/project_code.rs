use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sage_core::win32_path::simplified;
use serde_json::json;

use crate::catalog::ServerId;
use crate::error::{LspError, Result};
use crate::manager_types::{Launch, ServerKey};
use crate::spawn::run_contained_command;

const TOOLCHAIN: &str = "RUSTUP_TOOLCHAIN";
const NO_DOWNLOAD: [(&str, &str); 2] = [
    ("RUSTUP_AUTO_INSTALL", "0"),
    ("RUSTUP_DIST_SERVER", "file:///nonexistent"),
];
const TOOLCHAIN_TIMEOUT: Duration = Duration::from_secs(5);
const TOOLCHAIN_BYTES: usize = 4096;

pub(crate) fn runs_project_code(id: ServerId) -> bool {
    id == ServerId::RustAnalyzer
}

pub(crate) async fn limit_launch(launch: &mut Launch, key: &ServerKey) -> Result<()> {
    let root = simplified(&key.workspace_root);
    let manifests = cargo_manifests(&root);
    if manifests.is_empty() {
        return Err(LspError::PermissionNeeded {
            server: key.server_id.id(),
        });
    }
    launch.options = Some(json!({
        "linkedProjects": manifests,
        "cargo": {
            "buildScripts": { "enable": false },
            "extraEnv": {
                "RUSTC": "rustc",
                "RUSTC_WRAPPER": "",
                "RUSTC_WORKSPACE_WRAPPER": "",
                "CARGO_NET_OFFLINE": "true",
            },
        },
        "procMacro": { "enable": false },
        "checkOnSave": false,
    }));
    launch.env = installed_toolchain(&root).await;
    Ok(())
}

fn cargo_manifests(root: &Path) -> Vec<PathBuf> {
    let manifest = |dir: &Path| Some(dir.join("Cargo.toml")).filter(|path| path.is_file());
    if let Some(nearest) = root.ancestors().find_map(manifest) {
        return vec![nearest];
    }
    let children = std::fs::read_dir(root).into_iter().flatten().flatten();
    children
        .filter_map(|child| manifest(&child.path()))
        .collect()
}

pub(crate) async fn installed_toolchain(project: &Path) -> Vec<(OsString, OsString)> {
    let mut env = NO_DOWNLOAD.map(|(k, v)| (k.into(), v.into())).to_vec();
    let toolchain = toolchain_outside_project(&simplified(project), &env).await;
    env.push((TOOLCHAIN.into(), toolchain));
    env
}

async fn toolchain_outside_project(root: &Path, env: &[(OsString, OsString)]) -> OsString {
    if let Some(chosen) = std::env::var_os(TOOLCHAIN) {
        return chosen;
    }
    for dir in [root, &std::env::temp_dir()] {
        if let Some(name) = named_toolchain(dir, env).await {
            return name.into();
        }
    }
    "stable".into()
}

async fn named_toolchain(dir: &Path, env: &[(OsString, OsString)]) -> Option<String> {
    let args = ["show", "active-toolchain"].map(OsString::from);
    let (rustup, limits) = (Path::new("rustup"), (TOOLCHAIN_BYTES, TOOLCHAIN_BYTES));
    let run = run_contained_command(rustup, &args, dir, env, TOOLCHAIN_TIMEOUT, limits, None);
    let output = run.await.ok().filter(|output| output.success)?;
    let printed = String::from_utf8(output.stdout).ok()?;
    let name = printed.split_whitespace().next()?;
    (!name.contains(['/', '\\'])).then(|| name.to_owned())
}
