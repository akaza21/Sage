use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServerId {
    Vtsls,
    Oxlint,
    Biome,
    RustAnalyzer,
    CargoClippy,
    Ruff,
    Basedpyright,
    Gopls,
}

impl ServerId {
    pub const ALL: &'static [Self] = &[
        Self::Vtsls,
        Self::Oxlint,
        Self::Biome,
        Self::RustAnalyzer,
        Self::CargoClippy,
        Self::Ruff,
        Self::Basedpyright,
        Self::Gopls,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Vtsls => "vtsls",
            Self::Oxlint => "oxlint",
            Self::Biome => "biome",
            Self::RustAnalyzer => "rust-analyzer",
            Self::CargoClippy => "cargo-clippy",
            Self::Ruff => "ruff",
            Self::Basedpyright => "basedpyright",
            Self::Gopls => "gopls",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Vtsls => "vtsls (TypeScript / JavaScript)",
            Self::Oxlint => "oxlint",
            Self::Biome => "Biome",
            Self::RustAnalyzer => "rust-analyzer",
            Self::CargoClippy => "cargo clippy",
            Self::Ruff => "Ruff",
            Self::Basedpyright => "basedpyright",
            Self::Gopls => "gopls",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LspActivationMode {
    Off,
    LintOnly,
    #[default]
    OnDemand,
    Auto,
}

impl LspActivationMode {
    pub const fn allows_lint(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub const fn allows_on_demand(self) -> bool {
        matches!(self, Self::OnDemand | Self::Auto)
    }

    pub const fn allows_auto_start(self) -> bool {
        matches!(self, Self::Auto)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolKind {
    Lsp,
    Linter,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Raw,
    Gz,
    TarGz,
    Zip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    GithubReleaseArchive {
        repo: &'static str,
        archive: ArchiveFormat,
    },
    NpmPackage {
        package: &'static str,
        bin_name: &'static str,
    },
    GoInstall {
        module: &'static str,
    },
    CargoBuiltin,
    PipPackage {
        package: &'static str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerSpec {
    pub id: ServerId,
    pub display_name: &'static str,
    pub kind: ToolKind,
    pub languages: &'static [&'static str],
    pub extensions: &'static [&'static str],
    pub binary_name: &'static str,
    pub lsp_args: &'static [&'static str],
    pub lint_args: &'static [&'static str],
    pub install: InstallMethod,
}

pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "releases.astral.sh",
];

pub fn is_allowed_download_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed| lower == *allowed)
}

static CATALOG: &[ServerSpec] = &[
    ServerSpec {
        id: ServerId::Vtsls,
        display_name: "vtsls",
        kind: ToolKind::Lsp,
        languages: &[
            "typescript",
            "typescriptreact",
            "javascript",
            "javascriptreact",
        ],
        extensions: &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"],
        binary_name: "vtsls",
        lsp_args: &["--stdio"],
        lint_args: &[],
        install: InstallMethod::NpmPackage {
            package: "@vtsls/language-server",
            bin_name: "vtsls",
        },
    },
    ServerSpec {
        id: ServerId::Oxlint,
        display_name: "oxlint",
        kind: ToolKind::Linter,
        languages: &[
            "typescript",
            "typescriptreact",
            "javascript",
            "javascriptreact",
        ],
        extensions: &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"],
        binary_name: "oxlint",
        lsp_args: &[],
        lint_args: &["--format=json"],
        install: InstallMethod::GithubReleaseArchive {
            repo: "oxc-project/oxc",
            archive: ArchiveFormat::TarGz,
        },
    },
    ServerSpec {
        id: ServerId::Biome,
        display_name: "Biome",
        kind: ToolKind::Linter,
        languages: &[
            "typescript",
            "typescriptreact",
            "javascript",
            "javascriptreact",
            "json",
            "jsonc",
            "css",
        ],
        extensions: &[
            "ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs", "json", "jsonc", "css",
        ],
        binary_name: "biome",
        lsp_args: &[],
        lint_args: &["lint", "--reporter=json"],
        install: InstallMethod::GithubReleaseArchive {
            repo: "biomejs/biome",
            archive: ArchiveFormat::Raw,
        },
    },
    ServerSpec {
        id: ServerId::RustAnalyzer,
        display_name: "rust-analyzer",
        kind: ToolKind::Lsp,
        languages: &["rust"],
        extensions: &["rs"],
        binary_name: "rust-analyzer",
        lsp_args: &[],
        lint_args: &[],
        install: InstallMethod::GithubReleaseArchive {
            repo: "rust-lang/rust-analyzer",
            archive: ArchiveFormat::Gz,
        },
    },
    ServerSpec {
        id: ServerId::CargoClippy,
        display_name: "cargo clippy",
        kind: ToolKind::Linter,
        languages: &["rust"],
        extensions: &["rs"],
        binary_name: "cargo",
        lsp_args: &[],
        lint_args: &["clippy", "--message-format=json", "--quiet"],
        install: InstallMethod::CargoBuiltin,
    },
    ServerSpec {
        id: ServerId::Ruff,
        display_name: "Ruff",
        kind: ToolKind::Both,
        languages: &["python"],
        extensions: &["py", "pyi"],
        binary_name: "ruff",
        lsp_args: &["server"],
        lint_args: &["check", "--output-format=json", "--quiet"],
        install: InstallMethod::GithubReleaseArchive {
            repo: "astral-sh/ruff",
            archive: ArchiveFormat::TarGz,
        },
    },
    ServerSpec {
        id: ServerId::Basedpyright,
        display_name: "basedpyright",
        kind: ToolKind::Lsp,
        languages: &["python"],
        extensions: &["py", "pyi"],
        binary_name: "basedpyright-langserver",
        lsp_args: &["--stdio"],
        lint_args: &[],
        install: InstallMethod::PipPackage {
            package: "basedpyright",
        },
    },
    ServerSpec {
        id: ServerId::Gopls,
        display_name: "gopls",
        kind: ToolKind::Lsp,
        languages: &["go"],
        extensions: &["go"],
        binary_name: "gopls",
        lsp_args: &["serve"],
        lint_args: &[],
        install: InstallMethod::GoInstall {
            module: "golang.org/x/tools/gopls@latest",
        },
    },
];

pub fn catalog() -> &'static [ServerSpec] {
    CATALOG
}

pub fn spec_for(id: ServerId) -> &'static ServerSpec {
    CATALOG
        .iter()
        .find(|spec| spec.id == id)
        .expect("all ServerId variants are in CATALOG")
}

pub fn server_by_id(id: &str) -> Option<ServerId> {
    CATALOG
        .iter()
        .find(|spec| spec.id.id() == id)
        .map(|spec| spec.id)
}

pub fn language_id_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("typescriptreact"),
        "js" | "mjs" | "cjs" => Some("javascript"),
        "jsx" => Some("javascriptreact"),
        "rs" => Some("rust"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "json" => Some("json"),
        "jsonc" => Some("jsonc"),
        "css" => Some("css"),
        _ => None,
    }
}

pub fn servers_for_language(language_id: &str) -> Vec<&'static ServerSpec> {
    CATALOG
        .iter()
        .filter(|spec| spec.languages.contains(&language_id))
        .collect()
}

pub fn servers_for_path(path: &Path) -> Vec<&'static ServerSpec> {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return Vec::new();
    };
    let ext = ext.to_ascii_lowercase();
    CATALOG
        .iter()
        .filter(|spec| spec.extensions.contains(&ext.as_str()))
        .collect()
}

#[derive(Debug, Clone)]
pub struct LspPaths {
    root: PathBuf,
}

impl LspPaths {
    pub fn new(profile_or_app_data: impl AsRef<Path>) -> Self {
        Self {
            root: profile_or_app_data.as_ref().join("lsp"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn server_dir(&self, id: ServerId) -> PathBuf {
        self.root.join(id.id())
    }

    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn managed_binary_path(&self, id: ServerId) -> PathBuf {
        let exe = executable_names(spec_for(id).binary_name)
            .into_iter()
            .next()
            .unwrap_or_else(|| spec_for(id).binary_name.to_owned());
        self.server_dir(id).join(exe)
    }

    pub fn managed_binary_candidates(&self, id: ServerId) -> Vec<PathBuf> {
        let spec = spec_for(id);
        let dir = self.server_dir(id);
        let mut out = Vec::new();
        for name in executable_names(spec.binary_name) {
            out.push(dir.join(&name));
            out.push(dir.join("bin").join(&name));
            out.push(dir.join("node_modules").join(".bin").join(&name));
        }
        out
    }
}

pub fn resolve_binary(
    id: ServerId,
    paths: Option<&LspPaths>,
    custom_path: Option<&Path>,
) -> Option<PathBuf> {
    resolve_binary_with_path_env(id, paths, custom_path, std::env::var_os("PATH").as_deref())
}

pub fn resolve_binary_with_path_env(
    id: ServerId,
    paths: Option<&LspPaths>,
    custom_path: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(custom) = custom_path
        && custom.is_file()
    {
        return Some(custom.to_path_buf());
    }
    if let Some(paths) = paths {
        for candidate in paths.managed_binary_candidates(id) {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let path_env = path_env?;
    let names = executable_names(spec_for(id).binary_name);
    for dir in std::env::split_paths(path_env) {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn executable_names(base: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if base.ends_with(".exe") || base.ends_with(".cmd") || base.ends_with(".bat") {
            vec![base.to_owned()]
        } else {
            vec![
                format!("{base}.exe"),
                format!("{base}.cmd"),
                base.to_owned(),
            ]
        }
    }
    #[cfg(not(windows))]
    {
        vec![base.to_owned()]
    }
}
