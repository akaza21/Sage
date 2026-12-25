use std::{collections::VecDeque, fs::DirEntry, ops::Deref};

use crate::{
    Workspace,
    file_walk::{
        MAX_WORKSPACE_QUEUED_DIRECTORIES, WalkBufferAdmit, admit_queued_directory,
        admit_walk_dirent, walk_buffer_remaining,
    },
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles},
    path_glob::PathGlobs,
};

use super::{
    WorkspaceSearchOptions,
    engine::{SearchBudget, SearchEngine},
    file_prefetch::{FolderScans, Prefetch, QueuedFolder, WalkContext},
    file_scan::ScanQuery,
    path_filter::{directory_is_admitted, path_is_admitted},
    types::{MAX_RESOURCE_PATH_BYTES, WorkspaceSearchMatch, contract_join},
};

enum FolderEntry<'a> {
    Listed(Box<DirEntry>),
    ReadAhead(&'a DirEntry),
}

impl Deref for FolderEntry<'_> {
    type Target = DirEntry;

    fn deref(&self) -> &DirEntry {
        match self {
            Self::Listed(entry) => entry,
            Self::ReadAhead(entry) => entry,
        }
    }
}

impl SearchEngine {
    pub(super) fn search_root(
        &self,
        workspace: &Workspace,
        query: ScanQuery<'_>,
        options: &WorkspaceSearchOptions,
        excluded: &PathGlobs,
        matches: &mut Vec<WorkspaceSearchMatch>,
        budget: &mut SearchBudget,
    ) {
        let rules = IgnoreRules::load(
            workspace.root(),
            options.rules.use_ignore_files && !options.include_ignored,
            self.global_excludes.as_deref(),
        );
        let context = WalkContext {
            engine: self,
            workspace,
            rules: &rules,
            excluded,
            options,
            query,
        };
        std::thread::scope(|scope| {
            let mut prefetch = Prefetch::start(scope, context);
            let mut directories = VecDeque::from([QueuedFolder {
                path: workspace.root().to_path_buf(),
                relative: String::new(),
                depth: 0,
                parent_rules: FolderChain::default(),
            }]);
            let mut front = 0_u64;

            loop {
                if let Some(prefetch) = prefetch.as_mut() {
                    let deadline = budget.started_at.checked_add(self.limits.max_duration);
                    let bytes_left = self
                        .limits
                        .max_total_bytes
                        .saturating_sub(budget.bytes_scanned);
                    prefetch.submit_ahead(&directories, front, deadline, bytes_left);
                }
                let Some(QueuedFolder {
                    path: directory,
                    relative,
                    depth,
                    parent_rules,
                }) = directories.pop_front()
                else {
                    break;
                };
                if self.limit_reached(budget, matches.len()) {
                    budget.truncated = true;
                    break;
                }
                let listing = prefetch.as_mut().and_then(|prefetch| prefetch.take(front));
                // An expired read-ahead must not trigger another directory read.
                if self.limit_reached(budget, matches.len()) {
                    budget.truncated = true;
                    break;
                }
                front += 1;
                let (listed_ahead, mut ahead) = match listing {
                    Some(listing) => (
                        Some(listing.entries),
                        Some((listing.folder_rules, listing.scans)),
                    ),
                    None => (None, None),
                };
                let read_directory: Box<dyn Iterator<Item = Result<FolderEntry<'_>, ()>>> =
                    match &listed_ahead {
                        Some(entries) => {
                            Box::new(entries.iter().map(|entry| {
                                entry.as_ref().map(FolderEntry::ReadAhead).map_err(drop)
                            }))
                        }
                        None => match self.read_directory(&directory) {
                            Ok(entries) => Box::new(entries.map(|entry| {
                                entry.map(Box::new).map(FolderEntry::Listed).map_err(drop)
                            })),
                            Err(_) => {
                                budget.truncated = true;
                                continue;
                            }
                        },
                    };
                let mut entries = Vec::new();
                let mut rule_files = RuleFiles::default();
                let mut cut_short = false;
                for entry in read_directory {
                    if self.limit_reached(budget, matches.len())
                        || budget.entries_visited == self.limits.max_entries
                    {
                        budget.truncated = true;
                        cut_short = true;
                        break;
                    }
                    budget.entries_visited += 1;
                    if let Ok(entry) = &entry {
                        rule_files.note(&entry.file_name());
                    }
                    match entry {
                        Ok(entry) => match admit_walk_dirent(
                            &entry.file_name(),
                            entries.len(),
                            walk_buffer_remaining(budget.entries_visited, self.limits.max_entries),
                        ) {
                            WalkBufferAdmit::Skip => {}
                            WalkBufferAdmit::Keep => entries.push(entry),
                            WalkBufferAdmit::Cap => {
                                budget.truncated = true;
                                cut_short = true;
                                break;
                            }
                        },
                        Err(_) => {
                            budget.truncated = true;
                        }
                    }
                }
                if self.control.is_cancelled() {
                    budget.truncated = true;
                    break;
                }
                entries.sort_unstable_by_key(|entry| entry.file_name());
                // A listing cut short may have missed a rule file, so look for
                // them by name. What was read ahead assumed the whole listing.
                if cut_short {
                    rule_files = RuleFiles::probe(&directory);
                    ahead = None;
                }
                let (folder_rules, mut scans) = match ahead {
                    Some((folder_rules, scans)) => (folder_rules, scans),
                    None => (
                        rules.enter(&parent_rules, &relative, rule_files),
                        FolderScans::none(),
                    ),
                };

                for entry in entries {
                    if self.limit_reached(budget, matches.len()) {
                        budget.truncated = true;
                        break;
                    }
                    let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                        budget.truncated = true;
                        continue;
                    };
                    if name.contains('\\') || name.contains('/') {
                        budget.truncated = true;
                        continue;
                    }
                    let child_relative = contract_join(&relative, &name);
                    if child_relative.len() > MAX_RESOURCE_PATH_BYTES {
                        budget.truncated = true;
                        continue;
                    }
                    let file_type = match entry.file_type() {
                        Ok(file_type) => file_type,
                        Err(_) => {
                            budget.truncated = true;
                            continue;
                        }
                    };
                    if file_type.is_symlink() {
                        continue;
                    }
                    if excluded.matches(&child_relative)
                        || rules.is_ignored(&folder_rules, &child_relative, file_type.is_dir())
                    {
                        continue;
                    }
                    if file_type.is_dir() {
                        if !directory_is_admitted(
                            &child_relative,
                            &options.include_patterns,
                            &options.exclude_patterns,
                        ) {
                            continue;
                        }
                        if depth == self.limits.max_depth
                            || !admit_queued_directory(
                                directories.len(),
                                MAX_WORKSPACE_QUEUED_DIRECTORIES,
                            )
                        {
                            budget.truncated = true;
                        } else {
                            directories.push_back(QueuedFolder {
                                path: entry.path(),
                                relative: child_relative,
                                depth: depth + 1,
                                parent_rules: folder_rules.clone(),
                            });
                        }
                        continue;
                    }
                    if !file_type.is_file()
                        || !path_is_admitted(
                            &child_relative,
                            &options.include_patterns,
                            &options.exclude_patterns,
                        )
                    {
                        continue;
                    }
                    if budget.files_seen == self.limits.max_files {
                        budget.truncated = true;
                        break;
                    }
                    let scan = match scans.take(&name) {
                        Some(scan) => scan,
                        None => {
                            if self.limit_reached(budget, matches.len()) {
                                budget.truncated = true;
                                break;
                            }
                            let bytes_left = self
                                .limits
                                .max_total_bytes
                                .saturating_sub(budget.bytes_scanned);
                            self.scan_file(workspace, &child_relative, query, bytes_left)
                        }
                    };
                    budget.files_seen += 1;
                    self.apply_scan(scan, matches, budget);
                }
            }
        });
    }
}
