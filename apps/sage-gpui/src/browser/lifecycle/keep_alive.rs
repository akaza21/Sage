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
            let in_scope =
                |pid: Option<&str>| rule.project_id.is_none() || rule.project_id.as_deref() == pid;
            let by_app_id = tabs.iter().find_map(|&(id, pid, _, orig)| {
                let bound_app = pinned_tab_apps
                    .iter()
                    .any(|&(tid, aid)| tid == id && aid == rule.app_id.as_str());
                let origin_ok = orig.is_none() || orig == Some(rule.allowed_origin.as_str());
                (!claimed.contains(&id) && in_scope(pid) && bound_app && origin_ok).then_some(id)
            });
            let exact = by_app_id.or_else(|| {
                tabs.iter().find_map(|&(id, pid, url, _)| {
                    (!claimed.contains(&id)
                        && in_scope(pid)
                        && url == Some(rule.normalized_url.as_str()))
                    .then_some(id)
                })
            });
            let sticky = exact.or_else(|| {
                let bound = rule.bound_tab_id?;
                tabs.iter().find_map(|&(id, pid, _, orig)| {
                    (id == bound
                        && !claimed.contains(&id)
                        && in_scope(pid)
                        && orig == Some(rule.allowed_origin.as_str()))
                    .then_some(id)
                })
            });
            let matched = sticky.or_else(|| {
                tabs.iter()
                    .filter(|&&(id, pid, _, orig)| {
                        !claimed.contains(&id)
                            && in_scope(pid)
                            && orig == Some(rule.allowed_origin.as_str())
                    })
                    .max_by_key(|&&(id, _, _, _)| use_seqs.get(&id).copied().unwrap_or(0))
                    .map(|&(id, _, _, _)| id)
            });
            rule.bound_tab_id = matched;
            if let Some(id) = matched {
                claimed.insert(id);
            }
        }
        claimed
    }
}
