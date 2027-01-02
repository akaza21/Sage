use std::{
    fs::DirEntry,
    io,
    path::{Path, PathBuf},
    time::Instant,
};

use sage_core::error::AppResult;

use crate::{Workspace, file_walk::walk_over_cap, path_glob::PathGlobs};

use super::{
    WorkspaceSearchOptions,
    control::SearchControl,
    file_scan::ScanQuery,
    literal_match::search_query,
    path_filter::CompiledFilter,
    types::{SearchLimitReason, SearchLimits, WorkspaceSearchOutcome, validate_search},
};

pub(super) struct RootSearchParams<'a> {
    pub(super) query: ScanQuery<'a>,
    pub(super) use_ignore_files: bool,
    pub(super) filter: &'a CompiledFilter,
    pub(super) excluded: &'a PathGlobs,
}

impl Copy for RootSearchParams<'_> {}
impl Clone for RootSearchParams<'_> {
    fn clone(&self) -> Self {
        *self
    }
}

pub(crate) struct SearchEngine {
    pub(super) limits: SearchLimits,
    pub(super) global_excludes: Option<PathBuf>,
    pub(super) control: SearchControl,
    /// Threads a root's search may use, the walk's included.
    pub(super) threads: usize,
    #[cfg(test)]
    pub(super) test_clock: Option<TestClock>,
}

#[cfg(test)]
pub(super) struct TestClock {
    started_at: Instant,
    elapsed_nanos: std::sync::atomic::AtomicU64,
    slow_listing: Option<(PathBuf, std::time::Duration)>,
    cancel_after_slow_entries: Option<(SearchControl, std::sync::atomic::AtomicUsize)>,
}

#[cfg(test)]
impl TestClock {
    pub(super) fn new() -> Self {
        Self {
            started_at: Instant::now(),
            elapsed_nanos: std::sync::atomic::AtomicU64::new(0),
            slow_listing: None,
            cancel_after_slow_entries: None,
        }
    }

    pub(super) fn with_slow_listing(
        mut self,
        directory: PathBuf,
        per_entry: std::time::Duration,
    ) -> Self {
        self.slow_listing = Some((directory, per_entry));
        self
    }

    pub(super) fn cancel_after_slow_entries(
        mut self,
        control: SearchControl,
        entries: usize,
    ) -> Self {
        self.cancel_after_slow_entries =
            Some((control, std::sync::atomic::AtomicUsize::new(entries)));
        self
    }

    fn now(&self) -> Instant {
        use std::sync::atomic::Ordering;
        self.started_at
            + std::time::Duration::from_nanos(self.elapsed_nanos.load(Ordering::Relaxed))
    }

    fn read_directory_entry(&self, directory: &Path) {
        if let Some((slow, per_entry)) = &self.slow_listing
            && slow == directory
        {
            self.advance(*per_entry);
            if let Some((control, remaining)) = &self.cancel_after_slow_entries
                && remaining
                    .fetch_update(
                        std::sync::atomic::Ordering::Relaxed,
                        std::sync::atomic::Ordering::Relaxed,
                        |left| left.checked_sub(1),
                    )
                    .is_ok_and(|prev| prev == 1)
            {
                control.cancel();
            }
        }
    }

    fn advance(&self, duration: std::time::Duration) {
        use std::sync::atomic::Ordering;
        let step = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        self.elapsed_nanos.fetch_add(step, Ordering::Relaxed);
    }
}

pub(super) struct SearchBudget {
    pub(super) started_at: Instant,
    pub(super) files_seen: u64,
    pub(super) bytes_scanned: u64,
    pub(super) entries_visited: u64,
    /// A limit or an unreadable entry left something out.
    pub(super) truncated: bool,
    pub(super) limit_reason: Option<SearchLimitReason>,
}

impl SearchBudget {
    pub(super) fn record_limit(&mut self, reason: SearchLimitReason) {
        self.truncated = true;
        let rank = |r: SearchLimitReason| match r {
            SearchLimitReason::Results => 0,
            SearchLimitReason::Time => 1,
            SearchLimitReason::Bytes => 2,
            SearchLimitReason::Files => 3,
            SearchLimitReason::FileSize => 4,
        };
        if self
            .limit_reason
            .is_none_or(|existing| rank(reason) < rank(existing))
        {
            self.limit_reason = Some(reason);
        }
    }
}

impl SearchEngine {
    pub(crate) fn new(limits: SearchLimits) -> Self {
        Self {
            limits,
            global_excludes: None,
            control: SearchControl::default(),
            threads: super::file_prefetch::search_threads(),
            #[cfg(test)]
            test_clock: None,
        }
    }

    pub(super) fn with_global_excludes(mut self, path: Option<PathBuf>) -> Self {
        self.global_excludes = path;
        self
    }

    /// The matches in walk order, and whether some may be missing.
    pub(crate) fn search(
        &self,
        query: &str,
        options: &WorkspaceSearchOptions,
        workspaces: &[Workspace],
    ) -> AppResult<WorkspaceSearchOutcome> {
        validate_search(query, options)?;
        let literal = search_query(query, options.case_sensitive, options.use_regex)?;
        let scan = ScanQuery {
            literal: &literal,
            whole_word: options.whole_word,
        };
        let excluded = PathGlobs::new(if options.include_ignored {
            &[]
        } else {
            &options.rules.files_exclude
        });
        let filter = CompiledFilter::new(&options.include_patterns, &options.exclude_patterns);
        let mut matches = Vec::new();
        let mut budget = SearchBudget {
            started_at: self.now(),
            files_seen: 0,
            bytes_scanned: 0,
            entries_visited: 0,
            truncated: false,
            limit_reason: None,
        };
        let use_ignore_files = options.rules.use_ignore_files && !options.include_ignored;
        let root_params = RootSearchParams {
            query: scan,
            use_ignore_files,
            filter: &filter,
            excluded: &excluded,
        };
        for workspace in workspaces {
            if self.control.is_cancelled() {
                budget.truncated = true;
                break;
            }
            self.search_root_with_options(workspace, root_params, &mut matches, &mut budget);
        }
        if self.control.is_cancelled() {
            matches.clear();
            self.control.note_matches(0);
            budget.truncated = true;
        }
        Ok(WorkspaceSearchOutcome {
            matches,
            truncated: budget.truncated,
            limit_reason: budget.limit_reason,
        })
    }

    pub(super) fn check_limit(&self, budget: &mut SearchBudget, result_count: usize) -> bool {
        self.control.note_matches(result_count);
        if self.control.is_cancelled() {
            budget.truncated = true;
            return true;
        }
        if result_count >= self.limits.max_results {
            budget.record_limit(SearchLimitReason::Results);
            return true;
        }
        if self.out_of_time(budget.started_at) {
            budget.record_limit(SearchLimitReason::Time);
            return true;
        }
        if walk_over_cap(budget.files_seen, self.limits.max_files)
            || walk_over_cap(budget.entries_visited, self.limits.max_entries)
        {
            budget.record_limit(SearchLimitReason::Files);
            return true;
        }
        false
    }

    pub(super) fn read_directory(
        &self,
        directory: &Path,
    ) -> io::Result<impl Iterator<Item = io::Result<DirEntry>>> {
        Ok(std::fs::read_dir(directory)?.inspect(move |_| {
            #[cfg(test)]
            if let Some(clock) = &self.test_clock {
                clock.read_directory_entry(directory);
            }
        }))
    }

    pub(super) fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(clock) = &self.test_clock {
            return clock.now();
        }
        Instant::now()
    }

    pub(super) fn time_since(&self, started_at: Instant) -> std::time::Duration {
        self.now().saturating_duration_since(started_at)
    }

    pub(super) fn out_of_time(&self, started_at: Instant) -> bool {
        self.time_since(started_at) >= self.limits.max_duration
    }
}
