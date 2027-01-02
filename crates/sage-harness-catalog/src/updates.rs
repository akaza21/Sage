use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Duration,
};

use sage_acp_core::{
    InstalledHarness, ProbeLimits, ReleaseVersion, TerminalShellKind, authentic_descendant_file,
    authentic_regular_file, format_harness_terminal_command, run_bounded_command,
};

const NPM_PACKAGES: &[(&str, &str)] = &[
    ("codex", "@openai/codex"),
    ("claude-code", "@anthropic-ai/claude-code"),
    ("pi", sage_acp_core::PI_PACKAGE),
    ("opencode", "opencode-ai"),
];

const LOOKUP_LIMITS: ProbeLimits = ProbeLimits {
    command_deadline: Duration::from_secs(20),
    reap_deadline: Duration::from_millis(500),
    output_bytes_max: 16 * 1024,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedRelease {
    pub harness_id: &'static str,
    pub version: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSource {
    pub harness_id: &'static str,
    package: &'static str,
    command: String,
}

impl UpdateSource {
    pub fn package(&self) -> &'static str {
        self.package
    }

    pub fn command(&self) -> &str {
        &self.command
    }
}

pub fn update_sources<'a>(
    installed: impl IntoIterator<Item = &'a InstalledHarness>,
) -> Vec<UpdateSource> {
    installed
        .into_iter()
        .filter_map(|harness| {
            let package = npm_package(harness.id)?;
            Some(UpdateSource {
                harness_id: harness.id,
                package,
                command: update_command(harness.id, package, &harness.executable)?,
            })
        })
        .collect()
}

type LookupRunner<'a> = &'a dyn Fn(&Path, &[&OsStr], &Path) -> Option<Vec<u8>>;

pub fn published_releases(
    sources: &[UpdateSource],
    npm_check: &dyn Fn() -> bool,
) -> Option<Vec<PublishedRelease>> {
    lookup_releases(sources, npm_check, npm_cli, &run_lookup)
}

fn lookup_releases(
    sources: &[UpdateSource],
    npm_check: &dyn Fn() -> bool,
    locate_npm: fn() -> Option<(PathBuf, PathBuf)>,
    run: LookupRunner<'_>,
) -> Option<Vec<PublishedRelease>> {
    if !npm_check() {
        return None;
    }
    let (node, npm_cli) = locate_npm()?;
    let mut found = Vec::new();
    for source in sources {
        if !npm_check() {
            return None;
        }
        if let Some(version) = latest_version(&node, &npm_cli, source.package, run) {
            found.push(PublishedRelease {
                harness_id: source.harness_id,
                version,
                command: source.command.clone(),
            });
        }
    }
    (!found.is_empty()).then_some(found)
}

fn npm_package(harness_id: &str) -> Option<&'static str> {
    NPM_PACKAGES
        .iter()
        .find_map(|(id, package)| (*id == harness_id).then_some(*package))
}

fn update_command(harness_id: &str, package: &str, executable: &Path) -> Option<String> {
    let shell = TerminalShellKind::default_for_host();
    if npm_owned(executable, package) {
        Some(format_harness_terminal_command(
            &format!("npm install -g {package}@latest"),
            Some(executable),
            shell,
        ))
    } else if harness_id == "claude-code" && claude_installer_owned(executable) {
        Some(format_harness_terminal_command(
            "claude update",
            Some(executable),
            shell,
        ))
    } else {
        None
    }
}

/// npm keeps its `.cmd` launcher beside the `node_modules` that holds the agent; pnpm and yarn do not.
fn npm_owned(executable: &Path, package: &str) -> bool {
    let Some(name) = executable.file_stem() else {
        return false;
    };
    let launcher = Path::new(name).with_extension("cmd");
    let manifest = Path::new("node_modules").join(package).join("package.json");
    executable.ancestors().skip(1).any(|root| {
        authentic_descendant_file(root, &launcher) && authentic_descendant_file(root, &manifest)
    })
}

fn claude_installer_owned(executable: &Path) -> bool {
    #[cfg(unix)]
    {
        sage_acp_core::target(executable).is_some()
    }
    #[cfg(windows)]
    {
        let bin = executable.parent();
        executable.file_name() == Some(OsStr::new("claude.exe"))
            && bin.and_then(Path::file_name) == Some(OsStr::new("bin"))
            && bin.and_then(Path::parent).and_then(Path::file_name) == Some(OsStr::new(".local"))
    }
}

fn npm_cli() -> Option<(PathBuf, PathBuf)> {
    let script = Path::new("node_modules/npm/bin/npm-cli.js");
    sage_acp_core::node_candidates()
        .into_iter()
        .find_map(|node| {
            let dir = node.parent()?;
            if !authentic_regular_file(&node) {
                return None;
            }
            [dir.to_path_buf(), dir.parent()?.join("lib")]
                .into_iter()
                .find(|root| authentic_descendant_file(root, script))
                .map(|root| (node.clone(), root.join(script)))
        })
}

fn latest_version(
    node: &Path,
    npm_cli: &Path,
    package: &str,
    run: LookupRunner<'_>,
) -> Option<String> {
    let args = [
        npm_cli.as_os_str(),
        OsStr::new("view"),
        OsStr::new(package),
        OsStr::new("version"),
        OsStr::new("--fetch-retries=0"),
        OsStr::new("--fetch-timeout=15000"),
        OsStr::new("--no-update-notifier"),
        OsStr::new("--logs-max=0"),
    ];
    let npm_root = npm_cli.ancestors().nth(4)?;
    parse_published_version(&run(node, &args, npm_root)?)
}

fn run_lookup(node: &Path, args: &[&OsStr], directory: &Path) -> Option<Vec<u8>> {
    run_bounded_command(node, args, Some(directory), LOOKUP_LIMITS)
        .map(|output| output.stdout.bytes)
}

fn parse_published_version(stdout: &[u8]) -> Option<String> {
    let version = std::str::from_utf8(stdout)
        .ok()?
        .trim()
        .lines()
        .next_back()?
        .trim();
    ReleaseVersion::parse(version)
        .filter(|parsed| !parsed.is_prerelease() && !version.contains(char::is_whitespace))
        .map(|_| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_lookup_parses_only_final_releases_and_stops_when_disabled() {
        for (stdout, want) in [
            (&b"npm warn\n0.168.0\n"[..], Some("0.168.0")),
            (b"1.0.0-beta.1\n", None),
            (b"latest 0.168.0\n", None),
            (b"", None),
        ] {
            assert_eq!(parse_published_version(stdout).as_deref(), want);
        }
        let src = |harness_id, package| UpdateSource {
            harness_id,
            package,
            command: format!("npm install -g {package}@latest"),
        };
        let sources = [
            src("codex", "@openai/codex"),
            src("pi", sage_acp_core::PI_PACKAGE),
        ];
        fn npm() -> Option<(PathBuf, PathBuf)> {
            Some(("/n".into(), "/r/lib/node_modules/npm/bin/npm-cli.js".into()))
        }
        let (switch, calls) = (std::cell::Cell::new(false), std::cell::Cell::new(0usize));
        let run = |_: &Path, _: &[&OsStr], _: &Path| {
            calls.set(calls.get() + 1);
            switch.set(false);
            Some(b"0.168.0\n".to_vec())
        };
        assert_eq!(lookup_releases(&sources, &|| switch.get(), npm, &run), None);
        assert_eq!(calls.get(), 0);
        switch.set(true);
        assert_eq!(lookup_releases(&sources, &|| switch.get(), npm, &run), None);
        assert_eq!(calls.get(), 1);
    }
}
