use std::collections::{BTreeSet, HashMap};

use sage_workbench_store::PullRequestRecord;
use serde::{Deserialize, Serialize};

use crate::{ForgeStatus, RepoStateService};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchPullRequestTotal {
    pub host: String,
    pub repo: String,
    pub branch: String,
    pub total: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestsSnapshot {
    records: Vec<PullRequestRecord>,
    links: HashMap<String, Vec<usize>>,
    pub forges: HashMap<String, ForgeStatus>,
    pub branch_project: Option<String>,
    pub branch: Vec<PullRequestRecord>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub branch_roots: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branch_totals: Vec<BranchPullRequestTotal>,
    pub branch_forge: Option<(String, ForgeStatus)>,
    pub is_finding: bool,
    pub branch_error: Option<String>,
}

impl PullRequestsSnapshot {
    pub fn linked(&self) -> HashMap<String, Vec<PullRequestRecord>> {
        let records = |places: &[usize]| {
            let found = places.iter().filter_map(|place| self.records.get(*place));
            found.cloned().collect()
        };
        let links = self.links.iter();
        links
            .map(|(chat, places)| (chat.clone(), records(places)))
            .collect()
    }
}

impl RepoStateService {
    pub fn pull_requests_snapshot(&self) -> PullRequestsSnapshot {
        let mut records = Vec::new();
        let mut places = HashMap::new();
        let mut links = HashMap::new();
        for (chat, linked) in self.linked_pull_requests() {
            let mut in_chat = Vec::with_capacity(linked.len());
            for record in linked {
                let place = *places.entry(record.url.clone()).or_insert_with(|| {
                    records.push(record);
                    records.len() - 1
                });
                in_chat.push(place);
            }
            links.insert(chat, in_chat);
        }
        let hosts: BTreeSet<String> = records.iter().map(|record| record.host.clone()).collect();
        let forges = hosts.into_iter();
        let forges = forges.map(|host| {
            let status = self.forge_status(&host);
            (host, status)
        });
        let forges = forges.collect();
        let branch_project = self.subscribed_branch_project();
        let shown = branch_project.as_deref().unwrap_or_default();
        PullRequestsSnapshot {
            branch: self.branch_pull_requests(shown),
            branch_roots: self.branch_pull_request_roots(shown),
            branch_totals: self.branch_pull_request_totals(shown),
            branch_forge: self.branch_forge(shown),
            is_finding: self.is_finding_branch_pull_requests(shown),
            branch_error: self.branch_pull_requests_error(shown),
            records,
            links,
            forges,
            branch_project,
        }
    }
}
