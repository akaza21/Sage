//! Race-safe cached read-mark snapshot and optimistic override reconciliation (`#1395`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::ThreadMember;
use sage_host_protocol::id::HostId;

const MAX_READ_MARK_OVERRIDES: usize = 512;

#[derive(Debug, Clone, Copy)]
struct MarkOverride {
    generation: u64,
    unread: bool,
    read_through: i64,
}

/// Caches SQLite `chat_read_marks` across pagination batches and preserves local/remote
/// read/unread toggles that race with an in-flight background page read (`#1395`).
#[derive(Default)]
pub struct ReadMarksCache {
    generation: u64,
    baseline: Option<Arc<HashMap<String, i64>>>,
    overrides: HashMap<(Option<HostId>, String), MarkOverride>,
}

impl ReadMarksCache {
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn snapshot(&self) -> (u64, Option<Arc<HashMap<String, i64>>>) {
        (self.generation, self.baseline.clone())
    }

    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.baseline = None;
    }

    pub fn record_override(
        &mut self,
        host_id: Option<HostId>,
        chat_id: &str,
        unread: bool,
        now_ms: i64,
    ) {
        self.generation = self.generation.wrapping_add(1);
        let read_through = if unread { 0 } else { now_ms };
        if let Some(baseline) = &mut self.baseline {
            let map = Arc::make_mut(baseline);
            if unread {
                map.remove(chat_id);
            } else {
                map.insert(chat_id.to_owned(), read_through);
            }
        }
        self.overrides.insert(
            (host_id, chat_id.to_owned()),
            MarkOverride {
                generation: self.generation,
                unread,
                read_through,
            },
        );
        if self.overrides.len() > MAX_READ_MARK_OVERRIDES {
            let min_gen = self
                .overrides
                .values()
                .map(|v| v.generation)
                .min()
                .unwrap_or(0);
            self.overrides.retain(|_, v| v.generation > min_gen);
        }
    }

    /// Reconciles an incoming page's `unread` set against any UI-thread read/unread
    /// changes recorded while the background page read was in flight.
    pub fn reconcile_page(
        &mut self,
        host_id: HostId,
        snapshot_gen: u64,
        members: &[ThreadMember],
        unread: &mut HashSet<String>,
        fetched_baseline: Option<Arc<HashMap<String, i64>>>,
    ) {
        if let Some(mut fresh) = fetched_baseline {
            if snapshot_gen != self.generation {
                let map = Arc::make_mut(&mut fresh);
                for ((_, chat_id), ov) in &self.overrides {
                    if ov.generation > snapshot_gen {
                        if ov.unread {
                            map.remove(chat_id);
                        } else {
                            map.insert(chat_id.clone(), ov.read_through);
                        }
                    }
                }
            }
            self.baseline = Some(fresh);
        }

        if self.overrides.is_empty() {
            return;
        }
        for member in members {
            let chat_id = member.status.chat_id.as_str();
            let scoped = self.overrides.get(&(Some(host_id), chat_id.to_owned()));
            let global = self.overrides.get(&(None, chat_id.to_owned()));
            let latest = match (scoped, global) {
                (Some(a), Some(b)) => Some(if a.generation >= b.generation { a } else { b }),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let Some(ov) = latest else {
                continue;
            };
            if ov.generation > snapshot_gen {
                if ov.unread {
                    if finished_at(member).is_some() {
                        unread.insert(chat_id.to_owned());
                    }
                } else {
                    unread.remove(chat_id);
                }
            }
        }
    }
}

pub(crate) fn compute_unread_from_map(
    read: &HashMap<String, i64>,
    members: &[ThreadMember],
) -> HashSet<String> {
    members
        .iter()
        .filter_map(|member| Some((member.status.chat_id.as_str(), finished_at(member)?)))
        .filter(|(id, at)| read.get(*id).is_none_or(|read| read < at))
        .map(|(id, _)| id.to_owned())
        .collect()
}

pub(super) fn finished_at(member: &ThreadMember) -> Option<i64> {
    let turn = member.status.latest_turn.as_ref()?;
    let finished =
        matches!(turn.state, TurnState::Completed | TurnState::Failed) && !member.subagent;
    finished.then_some(turn.terminal_at)?
}

pub(super) fn newest_result(member: &ThreadMember) -> Option<(&str, i64)> {
    let turn = member.status.latest_turn.as_ref()?;
    let finished = matches!(turn.state, TurnState::Completed | TurnState::Failed);
    let at = finished.then_some(turn.terminal_at)??;
    Some((member.thread_id.as_str(), at))
}

pub(super) fn load_read_marks_map(
    runtime: &crate::runtime::BackendRuntime,
) -> Result<HashMap<String, i64>, String> {
    let marks = runtime
        .settings()
        .chat_read_marks()
        .map_err(|error| error.to_string())?
        .marks;
    Ok(marks
        .into_iter()
        .map(|mark| (mark.chat_id, mark.read_through))
        .collect())
}

pub(super) struct LoadedPage {
    pub(super) members: Vec<ThreadMember>,
    pub(super) reopened: Vec<String>,
    pub(super) unread: HashSet<String>,
    pub(super) fetched_baseline: Option<Arc<HashMap<String, i64>>>,
}

pub(super) fn load_page(
    runtime: &crate::runtime::BackendRuntime,
    host_id: HostId,
    threads: &[(String, String)],
    child_parents: &HashMap<String, String>,
    cached_read_marks: Option<Arc<HashMap<String, i64>>>,
) -> Result<LoadedPage, String> {
    let members = runtime
        .load_thread_members_batch_for_host(host_id, threads)?
        .members;
    let results = members.iter().flat_map(|member| {
        let own = newest_result(member);
        let parent = child_parents
            .get(&member.thread_id)
            .and_then(|parent_id| finished_at(member).map(|at| (parent_id.as_str(), at)));
        own.into_iter().chain(parent)
    });
    let reopened = runtime
        .settings()
        .reopen_done_before(results)
        .map_err(|error| error.to_string())?;
    let (unread, fetched_baseline) = match cached_read_marks {
        Some(map) => (compute_unread_from_map(&map, &members), None),
        None => {
            let map = load_read_marks_map(runtime)?;
            let unread = compute_unread_from_map(&map, &members);
            (unread, Some(Arc::new(map)))
        }
    };
    Ok(LoadedPage {
        members,
        reopened,
        unread,
        fetched_baseline,
    })
}

pub(in crate::state::threads) fn unread_chats(
    runtime: &crate::runtime::BackendRuntime,
    members: &[ThreadMember],
) -> Result<HashSet<String>, String> {
    let map = load_read_marks_map(runtime)?;
    Ok(compute_unread_from_map(&map, members))
}
