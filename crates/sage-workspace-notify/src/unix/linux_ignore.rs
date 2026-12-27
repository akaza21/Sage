use std::path::{Path, PathBuf};

use sage_workspace::ignore_rules::{FolderChain, IgnoreRules, RuleFiles, global_excludes_path};

pub(super) struct WatchIgnoreFilter {
    root: PathBuf,
    rules: IgnoreRules,
    root_chain: FolderChain,
}

impl WatchIgnoreFilter {
    pub(super) fn load(root: &Path) -> Self {
        let rules = IgnoreRules::load(root, true, global_excludes_path().as_deref());
        let root_chain = rules.enter(
            &FolderChain::default(),
            "",
            RuleFiles::probe(root).git_only(),
        );
        Self {
            root: root.to_path_buf(),
            rules,
            root_chain,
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

    pub(super) fn is_dir_ignored(&self, chain: &FolderChain, relative: &str) -> bool {
        self.rules.is_ignored(chain, relative, true)
    }

    pub(super) fn chain_for_dir(&self, relative: &str) -> Option<FolderChain> {
        let mut chain = self.root_chain.clone();
        let mut prefix = String::new();
        for seg in relative.split('/').filter(|s| !s.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            if self.rules.is_ignored(&chain, &prefix, true) {
                return None;
            }
            chain = self.enter_dir(&chain, &prefix);
        }
        Some(chain)
    }
}

pub(super) fn is_gitignore_relative(relative: &str) -> bool {
    relative.rsplit('/').next() == Some(".gitignore")
}
