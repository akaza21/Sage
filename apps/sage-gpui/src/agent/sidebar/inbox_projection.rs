//! Pure Inbox grouping, sorting, filtering, and git-branch resolution helpers
//! driven by persisted `SidebarEnrichment` preferences.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const ATTENTION_FADE_MS: u64 = 240;

use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_ui_model::{ChatRailStatusViewModel, RailSessionStatus};
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment};

use crate::state::{SidebarSortBy, sort_rail_chats};

use super::MAX_RAIL_CHATS;
use super::actions::format_relative_age;
use super::footer::DoneRowInfo;
use super::state_ops::SidebarSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InboxGroupBy {
    Status,
    Project,
    None,
}

impl InboxGroupBy {
    pub(super) fn from_key(key: &str) -> Self {
        match key {
            SidebarEnrichment::GROUP_PROJECT => Self::Project,
            SidebarEnrichment::GROUP_NONE => Self::None,
            _ => Self::Status,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InboxSortBy {
    LastActivity,
    Created,
}

impl InboxSortBy {
    pub(super) fn from_key(key: &str) -> Self {
        match key {
            SidebarEnrichment::SORT_CREATED => Self::Created,
            _ => Self::LastActivity,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InboxFilter {
    All,
    NeedsAttention,
    Working,
    HasPr,
}

impl InboxFilter {
    pub(super) fn from_key(key: &str) -> Self {
        match key {
            SidebarEnrichment::FILTER_NEEDS_ATTENTION => Self::NeedsAttention,
            SidebarEnrichment::FILTER_WORKING => Self::Working,
            SidebarEnrichment::FILTER_HAS_PR => Self::HasPr,
            _ => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxStatusBucket {
    NeedsAttention,
    Working,
    ReadyToReview,
}

/// True for an unsent placeholder `"New chat"` draft that has never run a turn or session.
pub fn is_empty_unsent_draft(chat: &AgentRailChat, vm: Option<ChatRailStatusViewModel>) -> bool {
    chat.finished_at.is_none()
        && chat.last_binding_id.is_none()
        && crate::shell::display_chat_title(&chat.title) == "New chat"
        && vm.is_none_or(|v| v.status == RailSessionStatus::Idle && v.attention.is_none())
}

/// True when `chat` has an unread assistant completion (`finished_at > read_through`),
/// never marking the active chat or a user-cancelled (`RailSessionStatus::Idle`) turn unread.
pub fn is_chat_unread(
    chat: &AgentRailChat,
    vm: Option<ChatRailStatusViewModel>,
    active_cid: Option<&str>,
    read_through: i64,
) -> bool {
    if active_cid == Some(chat.id.as_str()) {
        return false;
    }
    if vm.is_some_and(|v| v.status == RailSessionStatus::Idle) {
        return false;
    }
    chat.finished_at.is_some_and(|fin| read_through < fin)
}

pub fn classify_chat_bucket(
    vm: Option<ChatRailStatusViewModel>,
    unread: bool,
) -> InboxStatusBucket {
    if vm.is_some_and(|v| v.status == RailSessionStatus::Failed || v.attention.is_some()) {
        InboxStatusBucket::NeedsAttention
    } else if vm.is_some_and(|v| v.status == RailSessionStatus::Working) {
        InboxStatusBucket::Working
    } else if vm.is_some_and(|v| v.status == RailSessionStatus::Idle) {
        InboxStatusBucket::ReadyToReview
    } else if unread {
        InboxStatusBucket::NeedsAttention
    } else {
        InboxStatusBucket::ReadyToReview
    }
}

/// Pins visible Inbox chat status buckets and row order while the pointer hovers the list so
/// live updates never jump or reorder rows under the cursor (`S-110`). Newly attention-needing
/// rows break in with a short fade-in window.
#[derive(Debug, Default, Clone)]
pub struct InboxBucketStabilizer {
    hovered: bool,
    pinned: HashMap<String, InboxStatusBucket>,
    last_rendered: HashMap<String, InboxStatusBucket>,
    pinned_order: HashMap<String, usize>,
    last_order: HashMap<String, usize>,
    recent_attention: HashMap<String, Instant>,
}

impl InboxBucketStabilizer {
    pub fn is_hovered(&self) -> bool {
        self.hovered
    }

    /// Updates pointer hover state over the Inbox list; returns `true` when leaving hover
    /// cleared pinned buckets/order and requires a regroup render.
    pub fn set_hovered(&mut self, hovered: bool) -> bool {
        if self.hovered == hovered {
            return false;
        }
        self.hovered = hovered;
        if hovered {
            self.pinned = self.last_rendered.clone();
            self.pinned_order = self.last_order.clone();
            false
        } else {
            let had_pins = !self.pinned.is_empty() || !self.pinned_order.is_empty();
            self.pinned.clear();
            self.pinned_order.clear();
            had_pins
        }
    }

    pub fn reset(&mut self) -> bool {
        let changed = self.hovered || !self.pinned.is_empty() || !self.pinned_order.is_empty();
        self.hovered = false;
        self.pinned.clear();
        self.pinned_order.clear();
        self.recent_attention.clear();
        changed
    }

    pub fn clear_pins(&mut self) {
        self.pinned.clear();
        self.pinned_order.clear();
    }

    pub fn invalidate_chat(&mut self, chat_id: &str) {
        let now = Instant::now();
        self.recent_attention.retain(|_, ts| {
            now.saturating_duration_since(*ts) < Duration::from_millis(ATTENTION_FADE_MS * 2)
        });
        self.pinned.remove(chat_id);
        self.pinned_order.remove(chat_id);
        self.recent_attention.insert(chat_id.to_owned(), now);
    }

    pub fn is_attention_fading(&self, chat_id: &str) -> bool {
        self.recent_attention
            .get(chat_id)
            .is_some_and(|ts| ts.elapsed() < Duration::from_millis(ATTENTION_FADE_MS))
    }

    /// Preserves the hovered row order across live `updated_at` ticks while letting newly
    /// attention-needing rows insert cleanly at the top (`S-110`).
    pub fn stabilize_order<T>(&mut self, entries: &mut [T], id_of: impl Fn(&T) -> &str) {
        if self.hovered && !self.pinned_order.is_empty() {
            entries.sort_by_key(|entry| {
                let id = id_of(entry);
                if let Some(&pos) = self.pinned_order.get(id) {
                    (1u8, pos)
                } else if self.is_attention_fading(id) {
                    (0u8, 0)
                } else {
                    (2u8, usize::MAX)
                }
            });
        }
        self.last_order.clear();
        for (idx, entry) in entries.iter().enumerate() {
            self.last_order.insert(id_of(entry).to_owned(), idx);
        }
    }

    pub fn resolve(&mut self, chat_id: &str, live_bucket: InboxStatusBucket) -> InboxStatusBucket {
        let effective = if self.hovered {
            *self.pinned.entry(chat_id.to_owned()).or_insert(live_bucket)
        } else {
            live_bucket
        };
        self.last_rendered.insert(chat_id.to_owned(), effective);
        effective
    }

    pub fn retain_visible(&mut self, visible_ids: &HashSet<String>) {
        self.last_rendered.retain(|id, _| visible_ids.contains(id));
        self.last_order.retain(|id, _| visible_ids.contains(id));
        if self.hovered {
            self.pinned.retain(|id, _| visible_ids.contains(id));
            self.pinned_order.retain(|id, _| visible_ids.contains(id));
        }
    }
}

pub(super) fn matches_inbox_filter(
    filter: InboxFilter,
    bucket: InboxStatusBucket,
    has_pr: bool,
) -> bool {
    match filter {
        InboxFilter::All => true,
        InboxFilter::NeedsAttention => bucket == InboxStatusBucket::NeedsAttention,
        InboxFilter::Working => bucket == InboxStatusBucket::Working,
        InboxFilter::HasPr => has_pr,
    }
}

pub(super) fn sort_inbox_entries(
    entries: &mut [(&ProjectListItem, &AgentRailChat)],
    sort_by: InboxSortBy,
    created_at: &HashMap<String, i64>,
) {
    match sort_by {
        InboxSortBy::LastActivity => {
            entries.sort_by(|(_, a), (_, b)| {
                (!a.pinned)
                    .cmp(&!b.pinned)
                    .then_with(|| {
                        Reverse(a.updated_at.unwrap_or(0)).cmp(&Reverse(b.updated_at.unwrap_or(0)))
                    })
                    .then_with(|| Reverse(a.position).cmp(&Reverse(b.position)))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        InboxSortBy::Created => {
            entries.sort_by(|(_, a), (_, b)| {
                let a_created = created_at.get(&a.id).copied().or(a.updated_at).unwrap_or(0);
                let b_created = created_at.get(&b.id).copied().or(b.updated_at).unwrap_or(0);
                (!a.pinned)
                    .cmp(&!b.pinned)
                    .then_with(|| Reverse(a_created).cmp(&Reverse(b_created)))
                    .then_with(|| Reverse(a.position).cmp(&Reverse(b.position)))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }
}

pub(super) struct ProjectInboxGroup<'a> {
    pub(super) project_id: &'a str,
    pub(super) label: &'a str,
    pub(super) entries: Vec<(&'a ProjectListItem, &'a AgentRailChat)>,
}

pub(super) fn group_entries_by_project<'a>(
    entries: Vec<(&'a ProjectListItem, &'a AgentRailChat)>,
) -> Vec<ProjectInboxGroup<'a>> {
    let mut index_by_pid: HashMap<&'a str, usize> = HashMap::new();
    let mut groups: Vec<ProjectInboxGroup<'a>> = Vec::new();
    for (project, chat) in entries {
        if let Some(&idx) = index_by_pid.get(project.id.as_str()) {
            groups[idx].entries.push((project, chat));
        } else {
            let label = if project.name.trim().is_empty() {
                "No project"
            } else {
                project.name.as_str()
            };
            let idx = groups.len();
            index_by_pid.insert(project.id.as_str(), idx);
            groups.push(ProjectInboxGroup {
                project_id: project.id.as_str(),
                label,
                entries: vec![(project, chat)],
            });
        }
    }
    groups
}

pub(super) fn resolve_chat_branch<'a>(
    project_id: &str,
    project_branches: &'a HashMap<String, String>,
    linked_pr: Option<&'a ChatPullRequest>,
) -> Option<&'a str> {
    project_branches
        .get(project_id)
        .map(String::as_str)
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .or_else(|| {
            linked_pr
                .and_then(|pr| pr.head_ref.as_deref())
                .map(str::trim)
                .filter(|b| !b.is_empty())
        })
}

/// Resolves a chat's true harness brand from loaded sessions or SQLite `last_binding_id`,
/// returning `None` (generic icon) when unknown — never inheriting the composer's selected harness.
pub(super) fn resolve_chat_brand(
    chat: &AgentRailChat,
    chat_brands: &HashMap<String, HarnessBrand>,
    harnesses: &[HarnessDefinition],
) -> Option<HarnessBrand> {
    if let Some(brand) = chat_brands.get(&chat.id).copied() {
        return Some(brand);
    }
    let bid = chat.last_binding_id.as_deref()?;
    let canonical = sage_acp_service::canonical_access_binding_key(bid);
    harnesses
        .iter()
        .find(|h| {
            h.binding_id
                .as_deref()
                .is_some_and(|hb| crate::runtime::same_binding(hb, bid))
                || h.id == bid
        })
        .and_then(|h| h.brand)
        .or_else(|| {
            let curated_id = sage_acp_core::known_harness_id_for_binding(canonical).unwrap_or(bid);
            sage_acp_core::known_harness_spec(curated_id).and_then(|spec| spec.brand)
        })
}

pub(super) fn sorted_chats<'a>(
    projects: &'a [ProjectListItem],
    unscoped_chats: &'a [ProjectListItem],
    sort_by: SidebarSortBy,
) -> Vec<(&'a ProjectListItem, &'a AgentRailChat)> {
    let mut all: Vec<(&ProjectListItem, &AgentRailChat)> = projects
        .iter()
        .chain(unscoped_chats.iter())
        .flat_map(|p| p.rail_chats.iter().map(move |c| (p, c)))
        .collect();
    sort_rail_chats(&mut all, sort_by, |(_, c)| c);
    all.truncate(MAX_RAIL_CHATS);
    all
}

pub(super) fn collect_done_rows(snap: &SidebarSnapshot, now_ms: i64) -> Vec<DoneRowInfo> {
    let mut rows: Vec<(&ProjectListItem, &AgentRailChat)> = snap
        .projects
        .iter()
        .chain(snap.unscoped_chats.iter())
        .flat_map(|p| {
            p.rail_chats
                .iter()
                .filter(|c| snap.done_ids.contains(&c.id))
                .map(move |c| (p, c))
        })
        .collect();
    rows.sort_by_key(|(_, c)| Reverse(c.updated_at));
    rows.into_iter()
        .take(MAX_RAIL_CHATS)
        .map(|(p, c)| {
            let title = crate::shell::display_chat_title(&c.title);
            let age = if snap.show_timestamps {
                format_relative_age(c.updated_at, now_ms)
            } else {
                String::new()
            };
            DoneRowInfo {
                project_id: p.id.clone(),
                chat_id: c.id.clone(),
                title,
                pinned: c.pinned,
                project_name: (!p.name.trim().is_empty()).then(|| p.name.clone()),
                harness_brand: resolve_chat_brand(c, &snap.chat_brands, &snap.harnesses),
                linked_pr: snap
                    .pull_requests
                    .get(&c.id)
                    .and_then(|v| v.first())
                    .cloned(),
                age,
            }
        })
        .collect()
}
