use std::path::Path;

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
        matches!(self, Self::LintOnly | Self::Auto)
    }

    pub const fn allows_on_demand(self) -> bool {
        matches!(self, Self::OnDemand | Self::Auto)
    }

    pub const fn allows_auto_start(self) -> bool {
        matches!(self, Self::Auto)
    }
}

pub fn linter_allowed(
    mode: LspActivationMode,
    spec: &ServerSpec,
    globally_enabled: bool,
    project_opted_in: bool,
    explicitly_started: bool,
) -> bool {
    if !globally_enabled || !matches!(spec.kind, ToolKind::Linter | ToolKind::Both) {
        return false;
    }
    match mode {
        LspActivationMode::Off => false,
        LspActivationMode::LintOnly | LspActivationMode::Auto => {
            !spec.requires_project_opt_in || project_opted_in
        }
        LspActivationMode::OnDemand => {
            if spec.requires_project_opt_in {
                project_opted_in
            } else {
                explicitly_started || project_opted_in
            }
        }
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

pub fn archive_format_for_url(url: &str) -> ArchiveFormat {
    let trimmed = url.split(['?', '#']).next().unwrap_or(url);
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        ArchiveFormat::Zip
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        ArchiveFormat::TarGz
    } else if lower.ends_with(".gz") {
        ArchiveFormat::Gz
    } else {
        ArchiveFormat::Raw
    }
}

#[cfg(windows)]
const DEFAULT_ARCHIVE_COMPRESSED: ArchiveFormat = ArchiveFormat::Zip;
#[cfg(not(windows))]
const DEFAULT_ARCHIVE_COMPRESSED: ArchiveFormat = ArchiveFormat::TarGz;

#[cfg(windows)]
const DEFAULT_RA_ARCHIVE: ArchiveFormat = ArchiveFormat::Zip;
#[cfg(not(windows))]
const DEFAULT_RA_ARCHIVE: ArchiveFormat = ArchiveFormat::Gz;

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
    pub requires_project_opt_in: bool,
    pub languages: &'static [&'static str],
    pub extensions: &'static [&'static str],
    pub binary_name: &'static str,
    pub lsp_args: &'static [&'static str],
    pub lint_args: &'static [&'static str],
    pub install: InstallMethod,
}

pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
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

const TS_LANGS: &[&str] = &[
    "typescript",
    "typescriptreact",
    "javascript",
    "javascriptreact",
];
const TS_EXTS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"];
const BIOME_LANGS: &[&str] = &[
    "typescript",
    "typescriptreact",
    "javascript",
    "javascriptreact",
    "json",
    "jsonc",
    "css",
];
const BIOME_EXTS: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs", "json", "jsonc", "css",
];

macro_rules! define_catalog {
    ($($id:ident: $name:expr, $kind:ident, $opt_in:expr, $langs:expr, $exts:expr, $bin:expr, $lsp:expr, $lint:expr, $inst:expr;)*) => {
        static CATALOG: &[ServerSpec] = &[$(ServerSpec {
            id: ServerId::$id,
            display_name: $name,
            kind: ToolKind::$kind,
            requires_project_opt_in: $opt_in,
            languages: $langs,
            extensions: $exts,
            binary_name: $bin,
            lsp_args: $lsp,
            lint_args: $lint,
            install: $inst,
        }),*];
    };
}

define_catalog! {
    Vtsls: "vtsls", Lsp, false, TS_LANGS, TS_EXTS, "vtsls", &["--stdio"], &[], InstallMethod::NpmPackage { package: "@vtsls/language-server", bin_name: "vtsls" };
    Oxlint: "oxlint", Linter, false, TS_LANGS, TS_EXTS, "oxlint", &[], &["--format=json"], InstallMethod::GithubReleaseArchive { repo: "oxc-project/oxc", archive: DEFAULT_ARCHIVE_COMPRESSED };
    Biome: "Biome", Linter, false, BIOME_LANGS, BIOME_EXTS, "biome", &[], &["lint", "--reporter=json"], InstallMethod::GithubReleaseArchive { repo: "biomejs/biome", archive: ArchiveFormat::Raw };
    RustAnalyzer: "rust-analyzer", Lsp, true, &["rust"], &["rs"], "rust-analyzer", &[], &[], InstallMethod::GithubReleaseArchive { repo: "rust-lang/rust-analyzer", archive: DEFAULT_RA_ARCHIVE };
    CargoClippy: "cargo clippy", Linter, true, &["rust"], &["rs"], "cargo", &[], &["clippy", "--message-format=json", "--quiet"], InstallMethod::CargoBuiltin;
    Ruff: "Ruff", Both, false, &["python"], &["py", "pyi"], "ruff", &["server"], &["check", "--output-format=json", "--quiet"], InstallMethod::GithubReleaseArchive { repo: "astral-sh/ruff", archive: DEFAULT_ARCHIVE_COMPRESSED };
    Basedpyright: "basedpyright", Lsp, false, &["python"], &["py", "pyi"], "basedpyright-langserver", &["--stdio"], &[], InstallMethod::PipPackage { package: "basedpyright" };
    Gopls: "gopls", Lsp, false, &["go"], &["go"], "gopls", &["serve"], &[], InstallMethod::GoInstall { module: "golang.org/x/tools/gopls@latest" };
}

pub fn curated_release_asset(id: ServerId) -> Option<(&'static str, String, ArchiveFormat)> {
    curated_release_asset_for(id, std::env::consts::OS, std::env::consts::ARCH)
}

pub fn curated_release_asset_for(
    id: ServerId,
    os: &str,
    arch: &str,
) -> Option<(&'static str, String, ArchiveFormat)> {
    let spec = spec_for(id);
    let InstallMethod::GithubReleaseArchive { repo, .. } = spec.install else {
        return None;
    };
    let asset = if id == ServerId::Biome {
        let plat = match (os, arch) {
            ("windows", "x86_64") => "win32-x64.exe",
            ("windows", "aarch64") => "win32-arm64.exe",
            ("macos", "aarch64") => "darwin-arm64",
            ("macos", "x86_64") => "darwin-x64",
            ("linux", "x86_64") => "linux-x64",
            ("linux", "aarch64") => "linux-arm64",
            _ => return None,
        };
        format!("biome-{plat}")
    } else {
        let triple = match (os, arch) {
            ("windows", "x86_64") => "x86_64-pc-windows-msvc",
            ("windows", "aarch64") => "aarch64-pc-windows-msvc",
            ("macos", "aarch64") => "aarch64-apple-darwin",
            ("macos", "x86_64") => "x86_64-apple-darwin",
            ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
            ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
            _ => return None,
        };
        let ext = match (id, os) {
            (_, "windows") => "zip",
            (ServerId::RustAnalyzer, _) => "gz",
            _ => "tar.gz",
        };
        format!("{}-{triple}.{ext}", spec.binary_name)
    };
    let format = archive_format_for_url(&asset);
    Some((repo, asset, format))
}

pub fn catalog() -> &'static [ServerSpec] {
    CATALOG
}

pub fn spec_for(id: ServerId) -> &'static ServerSpec {
    CATALOG
        .iter()
        .find(|s| s.id == id)
        .expect("all ServerId variants are in CATALOG")
}

pub fn server_by_id(id: &str) -> Option<ServerId> {
    CATALOG.iter().find(|s| s.id.id() == id).map(|s| s.id)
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
        .filter(|s| s.languages.contains(&language_id))
        .collect()
}

pub fn servers_for_path(path: &Path) -> Vec<&'static ServerSpec> {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return Vec::new();
    };
    let ext = ext.to_ascii_lowercase();
    CATALOG
        .iter()
        .filter(|s| s.extensions.contains(&ext.as_str()))
        .collect()
}
