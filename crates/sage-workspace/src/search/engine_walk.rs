use std::collections::VecDeque;

use crate::{
    Workspace,
    file_walk::{MAX_WORKSPACE_QUEUED_DIRECTORIES, admit_queued_directory},
    ignore_rules::{FolderChain, IgnoreRules},
};

use super::{
    classify::{ClassifiedFolder, WalkContext, classify_directory},
    contained_dir::open_contained_dir,
    engine::{RootSearchParams, SearchBudget, SearchEngine},
    file_prefetch::{Prefetch, QueuedFolder},
    file_scan::{FileScan, ScanScratch},
    types::{SearchLimitReason, WorkspaceSearchMatch},
};

impl SearchEngine {
    pub(super) fn search_root_with_options(
        &self,
        workspace: &Workspace,
        params: RootSearchParams<'_>,
        matches: &mut Vec<WorkspaceSearchMatch>,
        budget: &mut SearchBudget,
    ) {
        if self.control.is_cancelled() {
            budget.truncated = true;
            return;
        }
        let rules = IgnoreRules::load(
            workspace.root(),
            params.use_ignore_files,
            self.global_excludes.as_deref(),
        );
        self.search_root_with_rules(workspace, params, &rules, matches, budget);
    }

    fn search_root_with_rules(
        &self,
        workspace: &Workspace,
        params: RootSearchParams<'_>,
        rules: &IgnoreRules,
        matches: &mut Vec<WorkspaceSearchMatch>,
        budget: &mut SearchBudget,
    ) {
        let RootSearchParams {
            query,
            filter,
            excluded,
            ..
        } = params;
        let context = WalkContext {
            engine: self,
            workspace,
            rules,
            excluded,
            filter,
            query,
        };
        let mut scratch = ScanScratch::new();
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
                if self.control.is_cancelled() {
                    budget.truncated = true;
                    break;
                }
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
                if self.check_limit(budget, matches.len()) {
                    break;
                }
                let listing = prefetch.as_mut().and_then(|prefetch| prefetch.take(front));
                if self.check_limit(budget, matches.len()) {
                    if let Some(listing) = listing
                        && let Some(scans) = listing.scans
                    {
                        scans.stop();
                    }
                    break;
                }
                front += 1;

                let usable_listing = match listing {
                    Some(listing)
                        if budget.entries_visited + listing.entries_visited
                            <= self.limits.max_entries =>
                    {
                        Some(listing)
                    }
                    Some(listing) => {
                        if let Some(scans) = listing.scans {
                            scans.stop();
                        }
                        None
                    }
                    None => None,
                };

                if let Some(listing) = usable_listing {
                    budget.entries_visited += listing.entries_visited;
                    if listing.had_error {
                        budget.truncated = true;
                    }
                    if listing.hit_entries_cap {
                        budget.record_limit(SearchLimitReason::Files);
                    }
                    enqueue_subdirs(
                        self,
                        listing.subdirs,
                        depth,
                        &listing.folder_rules,
                        &mut directories,
                        budget,
                    );
                    if let Some(scans) = listing.scans {
                        let wake = prefetch
                            .as_ref()
                            .expect("prefetch exists when listing came from prefetch")
                            .wake_workers();
                        for idx in 0..scans.len() {
                            if self.check_limit(budget, matches.len()) {
                                break;
                            }
                            if budget.files_seen == self.limits.max_files {
                                budget.record_limit(SearchLimitReason::Files);
                                break;
                            }
                            let bytes_left = self
                                .limits
                                .max_total_bytes
                                .saturating_sub(budget.bytes_scanned);
                            let scan = scans.take(
                                idx,
                                workspace,
                                self,
                                query,
                                bytes_left,
                                wake,
                                &mut scratch,
                            );
                            if matches!(scan, FileScan::Cancelled) {
                                budget.truncated = true;
                                break;
                            }
                            budget.files_seen += 1;
                            self.apply_scan(scan, matches, budget);
                        }
                        scans.stop();
                    }
                    continue;
                }

                let remaining = self
                    .limits
                    .max_entries
                    .saturating_sub(budget.entries_visited);
                let stopped = || self.control.is_cancelled() || self.out_of_time(budget.started_at);
                let Some(ClassifiedFolder {
                    entries_visited,
                    had_error,
                    hit_entries_cap,
                    subdirs,
                    files,
                    folder_rules,
                }) = classify_directory(
                    context,
                    &directory,
                    &relative,
                    &parent_rules,
                    remaining,
                    stopped,
                )
                else {
                    if self.check_limit(budget, matches.len()) {
                        break;
                    }
                    budget.truncated = true;
                    continue;
                };
                budget.entries_visited += entries_visited;
                if had_error {
                    budget.truncated = true;
                }
                if hit_entries_cap {
                    budget.record_limit(SearchLimitReason::Files);
                }
                enqueue_subdirs(
                    self,
                    subdirs,
                    depth,
                    &folder_rules,
                    &mut directories,
                    budget,
                );
                if files.is_empty() {
                    continue;
                }
                let dir = open_contained_dir(workspace, &relative).ok();
                for (name, child_relative) in files {
                    if self.check_limit(budget, matches.len()) {
                        break;
                    }
                    if budget.files_seen == self.limits.max_files {
                        budget.record_limit(SearchLimitReason::Files);
                        break;
                    }
                    let bytes_left = self
                        .limits
                        .max_total_bytes
                        .saturating_sub(budget.bytes_scanned);
                    let scan = self.scan_file(
                        workspace,
                        dir.as_ref(),
                        &child_relative,
                        &name,
                        query,
                        bytes_left,
                        &mut scratch,
                    );
                    if matches!(scan, FileScan::Cancelled) {
                        budget.truncated = true;
                        break;
                    }
                    budget.files_seen += 1;
                    self.apply_scan(scan, matches, budget);
                }
            }
        });
    }
}

fn enqueue_subdirs(
    engine: &SearchEngine,
    subdirs: Vec<(std::path::PathBuf, String)>,
    depth: usize,
    folder_rules: &FolderChain,
    directories: &mut VecDeque<QueuedFolder>,
    budget: &mut SearchBudget,
) {
    for (path, relative) in subdirs {
        if depth == engine.limits.max_depth
            || !admit_queued_directory(directories.len(), MAX_WORKSPACE_QUEUED_DIRECTORIES)
        {
            budget.record_limit(SearchLimitReason::Files);
        } else {
            directories.push_back(QueuedFolder {
                path,
                relative,
                depth: depth + 1,
                parent_rules: folder_rules.clone(),
            });
        }
    }
}
