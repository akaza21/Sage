use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::temp_dir::TestTempDir;

#[derive(Debug)]
pub struct TestFolders {
    base: TestTempDir,
}

impl TestFolders {
    pub fn new(prefix: &str) -> Self {
        Self {
            base: TestTempDir::new(prefix),
        }
    }

    pub fn path(&self) -> &Path {
        self.base.path()
    }

    pub fn root(&self, name: &str) -> PathBuf {
        let path = self.base.join(name);
        fs::create_dir_all(&path).expect("create test folder root");
        path
    }
}

pub fn read_runtime_budget_ms(manifest_dir: &str, key: &str) -> f64 {
    let budget_path = Path::new(manifest_dir)
        .join("..")
        .join("..")
        .join("docs")
        .join("performance")
        .join("budgets.json");
    let raw = fs::read_to_string(&budget_path).expect("read docs/performance/budgets.json");
    let runtime_start = raw
        .find("\"runtime\"")
        .expect("missing runtime object in budgets.json");
    let runtime_section = &raw[runtime_start..];
    let runtime_end = runtime_section
        .find('}')
        .expect("unterminated runtime object in budgets.json");
    let runtime_block = &runtime_section[..runtime_end];
    let needle = format!("\"{key}\"");
    let key_pos = runtime_block
        .find(&needle)
        .unwrap_or_else(|| panic!("missing numeric runtime.{key} in budgets.json"));
    let after_key = &runtime_block[key_pos + needle.len()..];
    let colon = after_key
        .find(':')
        .unwrap_or_else(|| panic!("missing colon for runtime.{key} in budgets.json"));
    let number_str = after_key[colon + 1..]
        .split([',', '\n', '\r', '}'])
        .next()
        .unwrap_or("")
        .trim();
    let value: f64 = number_str
        .parse()
        .unwrap_or_else(|_| panic!("missing numeric runtime.{key} in budgets.json"));
    assert!(
        value.is_finite() && value > 0.0,
        "runtime.{key} must be positive"
    );
    value
}

pub fn percentile_95(samples: &[f64]) -> f64 {
    assert!(!samples.is_empty(), "samples must not be empty");
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (sorted.len() * 95).div_ceil(100);
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

pub fn run_fixture_git(root: &Path, args: &[&str]) {
    fixture_git_stdout(root, args);
}

pub fn fixture_git_stdout(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(name);
    }
    let output = command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()
        .expect("spawn fixture git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("fixture git stdout is UTF-8")
}

pub fn init_fixture_git_repo(root: &Path) {
    run_fixture_git(root, &["init", "-q", "-b", "main"]);
    run_fixture_git(root, &["config", "user.email", "sage@example.invalid"]);
    run_fixture_git(root, &["config", "user.name", "Sage Fixture"]);
    run_fixture_git(root, &["config", "core.autocrlf", "false"]);
    run_fixture_git(root, &["config", "commit.gpgsign", "false"]);
}
