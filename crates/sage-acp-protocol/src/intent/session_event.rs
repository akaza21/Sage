use serde::{Deserialize, Serialize};

use super::{ExternalId, ModelId};
use crate::contract::RequiredText;

pub const SESSION_TITLE_BYTES: usize = 256;
pub const SESSION_NOTICE_TEXT_BYTES: usize = 1024;
pub(crate) const SESSION_NOTICE_SOURCE_BYTES: usize = 128;
pub const SESSION_ACTIVITY_KIND_BYTES: usize = 64;
pub const SESSION_ACTIVITY_LABEL_BYTES: usize = 256;
pub const SESSION_ACTIVITY_PROGRESS_BYTES: usize = 512;
pub const SESSION_ACTIVITY_COMMAND_LINE_BYTES: usize = 2048;
pub const SESSION_NOTICES_MAX: usize = 16;
pub const USAGE_LIMIT_LABEL_BYTES: usize = 128;
/// Live activity rows kept per session; terminal rows are evicted first.
pub const SESSION_ACTIVITIES_MAX: usize = 16;

#[path = "session_chrome.rs"]
mod chrome;
pub use chrome::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionNoticeLevel {
    Info,
    Warning,
    Error,
}

pub const UNTIL_NEXT_MESSAGE: &str = "untilNextMessage:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionNotice {
    /// Optional semantic problem kind + scope. Older records remain readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<RequiredText<1024>>,
    pub level: SessionNoticeLevel,
    /// Non-blocking harness diagnostics belong in Settings, not the transcript.
    #[serde(default)]
    pub diagnostic: bool,
    pub text: RequiredText<SESSION_NOTICE_TEXT_BYTES>,
    pub source: Option<RequiredText<SESSION_NOTICE_SOURCE_BYTES>>,
    /// Set when the notice reports a usage or rate limit; such notices show
    /// above the composer, not in the transcript. `Info` says the window is
    /// no longer near its limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<UsageLimitNotice>,
}

/// One usage window of the harness's account, as the harness reported it.
/// Its notice's `identity` names the window, so the latest report wins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageLimitNotice {
    /// Whose limit it is, as the user knows it.
    pub provider: RequiredText<USAGE_LIMIT_LABEL_BYTES>,
    /// What the window covers when it is narrower than the whole plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<RequiredText<USAGE_LIMIT_LABEL_BYTES>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u32>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionActivityState {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl SessionActivityState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// `id` is the harness's own identity and never leaves native code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionActivity {
    pub id: ExternalId,
    pub kind: RequiredText<SESSION_ACTIVITY_KIND_BYTES>,
    pub label: RequiredText<SESSION_ACTIVITY_LABEL_BYTES>,
    pub state: SessionActivityState,
    pub progress: Option<RequiredText<SESSION_ACTIVITY_PROGRESS_BYTES>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_line: Option<crate::contract::SafeText<SESSION_ACTIVITY_COMMAND_LINE_BYTES>>,
    /// The harness names the Turn before the batch's own (a hook that
    /// settles after its Turn ended), so the store records the row there.
    /// Routing only: the session surface never stores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_previous_turn: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stoppable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SessionScopedEvent {
    Notice(SessionNotice),
    /// The harness's session title; `None` when the harness cleared it.
    Title {
        title: Option<RequiredText<SESSION_TITLE_BYTES>>,
    },
    /// The model the harness reports it is actually using, which can differ
    /// from the one Sage requested (for example after a reroute).
    TurnModel {
        model_id: ModelId,
    },
    Activity(SessionActivity),
    /// The harness's whole composer chrome; each snapshot replaces the last.
    Chrome(SessionChrome),
}

impl SessionScopedEvent {
    /// Whether committing this event leaves a racing send current. This is
    /// an explicit allowlist of display-only facts; a new variant must be
    /// classified here before it compiles.
    pub(crate) fn is_send_neutral(&self) -> bool {
        match self {
            Self::Notice(_) | Self::Title { .. } | Self::Activity(_) | Self::Chrome(_) => true,
            // The effective model changes what a send runs against.
            Self::TurnModel { .. } => false,
        }
    }

    pub fn superseded_by(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Title { .. }, Self::Title { .. })
            | (Self::TurnModel { .. }, Self::TurnModel { .. })
            | (Self::Chrome(_), Self::Chrome(_)) => true,
            (Self::Activity(pending), Self::Activity(next)) => pending.id == next.id,
            _ => false,
        }
    }
}

/// Session events held while no Turn can own a durable write (activation
/// and the idle span before the first Turn).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSessionEvents<T = SessionScopedEvent> {
    events: Vec<T>,
}

impl<T> Default for PendingSessionEvents<T> {
    fn default() -> Self {
        Self { events: Vec::new() }
    }
}

pub(crate) const SESSION_PENDING_EVENTS_MAX: usize = 32;

impl<T> PendingSessionEvents<T> {
    pub fn push_with(&mut self, value: T, supersedes: impl Fn(&T, &T) -> bool) {
        if let Some(index) = self.events.iter().position(|old| supersedes(old, &value)) {
            self.events.remove(index);
        } else if self.events.len() == SESSION_PENDING_EVENTS_MAX {
            self.events.remove(0);
        }
        self.events.push(value);
    }

    pub fn take(&mut self) -> Vec<T> {
        std::mem::take(&mut self.events)
    }
}

impl PendingSessionEvents {
    pub fn push(&mut self, event: SessionScopedEvent) {
        self.push_with(event, SessionScopedEvent::superseded_by);
    }
}

/// How a surface change affects a racing send; the more disruptive wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SurfaceChange {
    SendNeutral,
    SendRelevant,
}

/// The title and notices are durable history. The model, activities and
/// chrome describe one live runtime epoch and reset when a new epoch reports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSurface {
    pub title: Option<RequiredText<SESSION_TITLE_BYTES>>,
    pub notices: Vec<SessionNotice>,
    pub live_epoch: u64,
    pub model_id: Option<ModelId>,
    pub activities: Vec<SessionActivity>,
    #[serde(default, skip_serializing_if = "SessionChrome::is_empty")]
    pub chrome: SessionChrome,
}

impl SessionSurface {
    pub fn is_bounded(&self) -> bool {
        self.notices.len() <= SESSION_NOTICES_MAX && self.activities.len() <= SESSION_ACTIVITIES_MAX
    }

    /// A new epoch's first event also resets the live model and activities;
    /// dropping a model is a send-relevant change whatever the event's own kind.
    pub fn apply(
        &mut self,
        runtime_epoch: u64,
        event: &SessionScopedEvent,
    ) -> Option<SurfaceChange> {
        let mut change = None;
        if self.live_epoch != runtime_epoch {
            if self.model_id.take().is_some() {
                change = Some(SurfaceChange::SendRelevant);
            } else if !self.activities.is_empty() || !self.chrome.is_empty() {
                change = Some(SurfaceChange::SendNeutral);
            }
            self.live_epoch = runtime_epoch;
            self.activities.clear();
            self.chrome = SessionChrome::default();
        }
        let changed = match event {
            SessionScopedEvent::Title { title } => replace(&mut self.title, title.as_ref()),
            SessionScopedEvent::TurnModel { model_id } => {
                replace(&mut self.model_id, Some(model_id))
            }
            SessionScopedEvent::Notice(notice) => self.push_notice(notice),
            SessionScopedEvent::Activity(activity) => self.upsert_activity(activity),
            SessionScopedEvent::Chrome(chrome) => {
                let changed = &self.chrome != chrome;
                self.chrome = chrome.clone();
                changed
            }
        };
        if changed {
            change = change.max(Some(if event.is_send_neutral() {
                SurfaceChange::SendNeutral
            } else {
                SurfaceChange::SendRelevant
            }));
        }
        change
    }

    /// Drops the least valuable display row: the harness's composer offer,
    /// then its widgets, then the oldest notice, then the oldest finished
    /// activity, then the oldest running one. Returns false when nothing is
    /// left to drop.
    pub fn evict_oldest(&mut self) -> bool {
        if self.chrome.evict_largest() {
            return true;
        }
        if !self.notices.is_empty() {
            self.notices.remove(0);
            return true;
        }
        if self.activities.is_empty() {
            return false;
        }
        let evicted = self
            .activities
            .iter()
            .position(|row| row.state.is_terminal())
            .unwrap_or(0);
        self.activities.remove(evicted);
        true
    }

    fn push_notice(&mut self, notice: &SessionNotice) -> bool {
        let all_clear = notice.usage_limit.is_some() && notice.level == SessionNoticeLevel::Info;
        if let Some(existing) = self
            .notices
            .iter_mut()
            .find(|stored| notice.identity.is_some() && stored.identity == notice.identity)
        {
            // A usage window's latest report wins, even at a lower level; a
            // cleared window ignores further all-clears.
            let lower = existing.level > notice.level && notice.usage_limit.is_none();
            let cleared = all_clear && existing.level == SessionNoticeLevel::Info;
            if existing == notice || lower || cleared {
                return false;
            }
            *existing = notice.clone();
            return true;
        }
        // An all-clear for a window never warned about says nothing.
        if all_clear || self.notices.contains(notice) {
            return false;
        }
        if self.notices.len() == SESSION_NOTICES_MAX {
            self.notices.remove(0);
        }
        self.notices.push(notice.clone());
        true
    }

    fn upsert_activity(&mut self, activity: &SessionActivity) -> bool {
        let mut activity = SessionActivity {
            in_previous_turn: false,
            ..activity.clone()
        };
        if let Some(existing) = self.activities.iter_mut().find(|row| row.id == activity.id) {
            if activity.command_line.is_none() {
                activity.command_line = existing.command_line.clone();
            }
            if existing == &activity {
                return false;
            }
            *existing = activity;
            return true;
        }
        if self.activities.len() == SESSION_ACTIVITIES_MAX {
            let evicted = self
                .activities
                .iter()
                .position(|row| row.state.is_terminal())
                .unwrap_or(0);
            self.activities.remove(evicted);
        }
        self.activities.push(activity);
        true
    }
}

fn replace<T: Clone + PartialEq>(slot: &mut Option<T>, value: Option<&T>) -> bool {
    if slot.as_ref() == value {
        return false;
    }
    *slot = value.cloned();
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSurfaceView {
    pub activities: Vec<SessionActivityView>,
    /// The live epoch's harness chrome, when it has any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chrome: Option<SessionChromeView>,
    /// The latest turn, when the running session can undo its file changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo_turn: Option<crate::contract::SageTurnId>,
    /// Undo removes the turn from the conversation only; its file changes
    /// stay.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo_keeps_files: bool,
    /// The session previews file rewinds, so Undo restores files only after
    /// the same dry run and conflict check as Rewind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo_previews_files: bool,
}

/// Its key is a digest of the harness's
/// id, which stays in native code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionActivityView {
    pub key: String,
    pub kind: RequiredText<SESSION_ACTIVITY_KIND_BYTES>,
    pub label: RequiredText<SESSION_ACTIVITY_LABEL_BYTES>,
    pub state: SessionActivityState,
    pub progress: Option<RequiredText<SESSION_ACTIVITY_PROGRESS_BYTES>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_line: Option<crate::contract::SafeText<SESSION_ACTIVITY_COMMAND_LINE_BYTES>>,
    pub stoppable: bool,
}

impl SessionSurface {
    pub fn view(&self, runtime_epoch: Option<u64>) -> SessionSurfaceView {
        let live = runtime_epoch == Some(self.live_epoch);
        SessionSurfaceView {
            activities: self
                .activities
                .iter()
                .filter(|_| live)
                .map(|activity| SessionActivityView {
                    key: activity_key(&activity.id),
                    kind: activity.kind.clone(),
                    label: activity.label.clone(),
                    state: activity.state,
                    progress: activity.progress.clone(),
                    command_line: activity.command_line.clone(),
                    stoppable: activity.stoppable && !activity.state.is_terminal(),
                })
                .collect(),
            chrome: (live && !self.chrome.is_empty()).then(|| self.chrome.view(self.live_epoch)),
            undo_turn: None,
            undo_keeps_files: false,
            undo_previews_files: false,
        }
    }

    /// Background tasks retained from an earlier or non-live session/epoch in
    /// the same chat. Never stoppable; any non-terminal row from a superseded
    /// session is reported as cancelled.
    pub fn historical_background_tasks(&self) -> Vec<SessionActivityView> {
        self.activities
            .iter()
            .filter(|activity| activity.kind.as_str() == "backgroundTask")
            .map(|activity| SessionActivityView {
                key: activity_key(&activity.id),
                kind: activity.kind.clone(),
                label: activity.label.clone(),
                state: if activity.state.is_terminal() {
                    activity.state
                } else {
                    SessionActivityState::Cancelled
                },
                progress: activity.progress.clone(),
                command_line: activity.command_line.clone(),
                stoppable: false,
            })
            .collect()
    }

    pub fn activity_id(&self, key: &str) -> Option<&ExternalId> {
        self.activities
            .iter()
            .map(|activity| &activity.id)
            .find(|id| activity_key(id) == key)
    }
}

fn activity_key(id: &ExternalId) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(id.as_str().as_bytes());
    digest[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(any(test, feature = "test-support"))]
#[path = "session_event_fixtures.rs"]
pub mod fixtures;

#[cfg(test)]
#[path = "session_event_tests.rs"]
mod tests;
