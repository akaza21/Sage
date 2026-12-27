use std::collections::HashSet;
use std::os::raw::c_int;
use std::path::{Path, PathBuf};

use sage_workspace::ignore_rules::{FolderChain, IgnoreRules, RuleFiles, global_excludes_path};

pub(super) enum DirWatchMode {
    Skip,
    Shallow,
    Recursive(FolderChain, bool),
}

pub(super) struct WatchIgnoreFilter {
    root: PathBuf,
    rules: IgnoreRules,
    root_chain: FolderChain,
    tracked_dirs: HashSet<String>,
}

impl WatchIgnoreFilter {
    pub(super) fn load(root: &Path) -> Self {
        let rules = IgnoreRules::load(root, true, global_excludes_path().as_deref());
        let root_chain = rules.enter(
            &FolderChain::default(),
            "",
            RuleFiles::probe(root).git_only(),
        );
        let tracked_dirs =
            super::super::super::tracked::tracked_dir_prefixes(root).unwrap_or_default();
        Self {
            root: root.to_path_buf(),
            rules,
            root_chain,
            tracked_dirs,
        }
    }

    pub(super) fn root_chain(&self) -> FolderChain {
        self.root_chain.clone()
    }

    pub(super) fn enter_dir(&self, parent: &FolderChain, relative: &str) -> FolderChain {
        if relative.is_empty() {
            return self.root_chain.clone();
        }
        self.rules.enter(
            parent,
            relative,
            RuleFiles::probe(&self.root.join(relative)).git_only(),
        )
    }

    fn has_tracked_under(&self, relative: &str) -> bool {
        self.tracked_dirs.contains(relative)
    }

    pub(super) fn child_watch_decision(
        &self,
        chain: &FolderChain,
        inside_ignored: bool,
        child_rel: &str,
    ) -> (bool, bool, bool) {
        if inside_ignored {
            (!self.has_tracked_under(child_rel), false, true)
        } else if self.rules.is_ignored(chain, child_rel, true) {
            let has_tracked = self.has_tracked_under(child_rel);
            (false, !has_tracked, has_tracked)
        } else {
            (false, false, false)
        }
    }

    pub(super) fn exclude_dir(&self) -> Option<PathBuf> {
        let (_, common_dir) = sage_git::change_stamp::git_dirs(&self.root)?;
        let info = common_dir.join("info");
        info.is_dir().then_some(info)
    }

    pub(super) fn dir_watch_mode(&self, relative: &str) -> DirWatchMode {
        let mut chain = self.root_chain.clone();
        let mut prefix = String::new();
        let mut ignored_ancestor = false;
        let parts: Vec<&str> = relative.split('/').filter(|s| !s.is_empty()).collect();
        for (idx, seg) in parts.iter().enumerate() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            let is_last = idx + 1 == parts.len();
            if ignored_ancestor {
                if !self.has_tracked_under(&prefix) {
                    return DirWatchMode::Skip;
                }
            } else if self.rules.is_ignored(&chain, &prefix, true) {
                if self.has_tracked_under(&prefix) {
                    ignored_ancestor = true;
                } else if is_last {
                    return DirWatchMode::Shallow;
                } else {
                    return DirWatchMode::Skip;
                }
            }
            chain = self.enter_dir(&chain, &prefix);
        }
        DirWatchMode::Recursive(chain, ignored_ancestor)
    }
}

pub(super) fn reload_filter_and_exclude_watch(
    root: &Path,
    fd: c_int,
    exclude_watch: &mut Option<c_int>,
    mask: u32,
) -> WatchIgnoreFilter {
    let filter = WatchIgnoreFilter::load(root);
    let dir = filter.exclude_dir();
    let next = dir
        .as_deref()
        .and_then(|d| super::poll::add_path_watch(fd, d, mask).ok());
    if let Some(old) = exclude_watch.take()
        && next != Some(old)
    {
        super::poll::rm_watch(fd, old);
    }
    *exclude_watch = next;
    filter
}

pub(super) fn detect_ignore_rule_changes(
    prepared: &super::Prepared,
    batch: &super::super::super::unix_events::InotifyBatch,
    raw: &[u8],
) -> (bool, bool) {
    let gitignore = prepared.ignore_filter.is_some()
        && batch
            .deliveries
            .iter()
            .any(|(rel, _)| is_gitignore_relative(rel));
    let exclude = prepared.exclude_watch.is_some_and(|wd| {
        super::super::super::unix_events::inotify_bytes_touched_watch_file(raw, wd, b"exclude")
    });
    (gitignore, exclude)
}

fn is_gitignore_relative(relative: &str) -> bool {
    relative.rsplit('/').next() == Some(".gitignore") || relative == ".git/info/exclude"
}

pub(super) fn apply_dir_events(
    prepared: &mut super::Prepared,
    batch: &super::super::super::unix_events::InotifyBatch,
    skip: super::super::super::unix_events::SkipFolder,
) -> bool {
    let mut enospc_hit = false;
    for rel in &batch.removed_dirs {
        for watch in prepared.folders.remove_subtree(rel) {
            super::poll::rm_watch(prepared.fd, watch);
        }
    }
    for rel in &batch.created_dirs {
        let (truncation, unwatched) = super::add_subdir_tree(prepared, rel, skip);
        match truncation {
            super::poll::Truncation::Enospc => {
                enospc_hit = true;
                prepared.truncation = super::poll::Truncation::Enospc;
                prepared.unwatched.add_roots(&prepared.root, unwatched);
            }
            super::poll::Truncation::Cap
                if prepared.truncation != super::poll::Truncation::Enospc =>
            {
                prepared.truncation = super::poll::Truncation::Cap;
                prepared.unwatched.add_roots(&prepared.root, unwatched);
            }
            _ => {}
        }
    }
    enospc_hit
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use sage_test_support::temp_dir::TestTempDir;

    use super::{DirWatchMode, WatchIgnoreFilter};

    #[test]
    fn dir_watch_mode_below_ignored_dir_only_recurses_into_tracked_ancestors() {
        let dir = TestTempDir::new("sage-linux-ignore-vendor-tracked");
        fs::create_dir_all(dir.join("vendor/keep/sub")).unwrap();
        fs::create_dir_all(dir.join("vendor/untracked/deep")).unwrap();
        fs::write(dir.join(".gitignore"), "vendor/\n").unwrap();
        fs::write(dir.join("vendor/keep/sub/a.rs"), "pub fn a() {}\n").unwrap();
        fs::write(dir.join("vendor/untracked/deep/b.rs"), "pub fn b() {}\n").unwrap();

        let git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@sage.dev"]);
        git(&["config", "user.name", "Sage Test"]);
        git(&["add", ".gitignore"]);
        git(&["add", "-f", "vendor/keep/sub/a.rs"]);
        git(&["commit", "-q", "-m", "init"]);

        let filter = WatchIgnoreFilter::load(&dir);
        assert!(matches!(
            filter.dir_watch_mode("vendor"),
            DirWatchMode::Recursive(_, true)
        ));
        assert!(matches!(
            filter.dir_watch_mode("vendor/keep"),
            DirWatchMode::Recursive(_, true)
        ));
        assert!(matches!(
            filter.dir_watch_mode("vendor/untracked"),
            DirWatchMode::Skip
        ));
        assert!(matches!(
            filter.dir_watch_mode("vendor/untracked/deep"),
            DirWatchMode::Skip
        ));
    }
}
