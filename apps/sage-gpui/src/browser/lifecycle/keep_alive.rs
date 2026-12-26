//! Cross-project sticky `keep_alive` pinned-app rule resolution (`T2.1`, `PBP-3`, `PBP-8`).

use std::collections::{HashMap, HashSet};

/// `(tab_id, project_id, normalized_url, origin)` descriptor for keep-alive matching.
pub type KeepAliveTabRef<'a> = (u64, Option<&'a str>, Option<&'a str>, Option<&'a str>);

/// Bound keep-alive pinned-app rule owned by `BrowserTabLifecycle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepAliveRule {
    pub app_id: String,
    pub normalized_url: String,
    pub allowed_origin: String,
    pub project_id: Option<String>,
    pub bound_tab_id: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct KeepAliveState {
    rev: Option<u64>,
    projects: Vec<Option<String>>,
    rules: Vec<KeepAliveRule>,
}

impl KeepAliveState {
    pub(super) fn begin_refresh(&mut self, rev: u64, projects: &[Option<String>]) -> bool {
        let stale = self.rev != Some(rev) || projects.iter().any(|p| !self.projects.contains(p));
        if stale {
            self.rev = Some(rev);
            self.projects = projects.to_vec();
        }
        stale
    }

    pub(super) fn apply(&mut self, rev: u64, mut rules: Vec<KeepAliveRule>) {
        if self.rev.is_some_and(|cur| cur != rev) {
            return;
        }
        rules.truncate(2);
        for rule in &mut rules {
            if let Some(prev) = self.rules.iter().find(|r| r.app_id == rule.app_id) {
                rule.bound_tab_id = prev.bound_tab_id;
            }
        }
        self.rev = Some(rev);
        self.rules = rules;
    }

    pub(super) fn resolve(
        &mut self,
        tabs: &[KeepAliveTabRef<'_>],
        pinned_tab_apps: &[(u64, &str)],
        use_seqs: &HashMap<u64, u64>,
    ) -> HashSet<u64> {
        let mut claimed = HashSet::new();
        for rule in &mut self.rules {
            let open: Vec<_> = tabs
                .iter()
                .filter(|&&(id, pid, ..)| {
                    !claimed.contains(&id)
                        && (rule.project_id.is_none() || rule.project_id.as_deref() == pid)
                })
                .collect();
            let runs_app = |id| pinned_tab_apps.contains(&(id, rule.app_id.as_str()));
            let at_origin = |origin| origin == Some(rule.allowed_origin.as_str());
            let matched = open
                .iter()
                .find(|&&&(id, _, _, origin)| {
                    runs_app(id) && (origin.is_none() || at_origin(origin))
                })
                .or_else(|| {
                    open.iter()
                        .find(|&&&(_, _, url, _)| url == Some(rule.normalized_url.as_str()))
                })
                .or_else(|| {
                    open.iter().find(|&&&(id, _, _, origin)| {
                        rule.bound_tab_id == Some(id) && at_origin(origin)
                    })
                })
                .or_else(|| {
                    open.iter()
                        .filter(|&&&(_, _, _, origin)| at_origin(origin))
                        .max_by_key(|&&&(id, ..)| use_seqs.get(&id).copied().unwrap_or(0))
                })
                .map(|&&(id, ..)| id);
            rule.bound_tab_id = matched;
            claimed.extend(matched);
        }
        claimed
    }
}
