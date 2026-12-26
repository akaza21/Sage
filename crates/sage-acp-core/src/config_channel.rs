use sage_acp_protocol::{
    contract::ContractError,
    scheduler::RuntimeOwner,
    session_config::{
        ConfigIntent, ConfigMutation, ConfigRevision, SessionConfig, SessionConfigError,
        SessionConfigOverlay,
        reported::{changes, same_target},
    },
};
use sage_core::sync::lock;
use std::sync::{Arc, Condvar, Mutex};
use thiserror::Error;

mod restore_gate;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigChannelError {
    #[error("no live session config")]
    NoLiveSessionConfig,
    #[error("stale session config revision")]
    StaleRevision,
    #[error(transparent)]
    SessionConfig(#[from] SessionConfigError),
    #[error(transparent)]
    Contract(#[from] ContractError),
}

struct Entry {
    owner: RuntimeOwner,
    live: bool,
    overlay: Option<SessionConfigOverlay>,
    restore_pending: bool,
    new_session: bool,
    restoring: bool,
    hydration: restore_gate::Hydration,
    held: Vec<ConfigMutation>,
}

impl Entry {
    fn set_overlay(&mut self, config_revision: ConfigRevision, config: Option<SessionConfig>) {
        self.overlay = Some(SessionConfigOverlay {
            sage_agent_session_id: self.owner.session_id.clone(),
            runtime_epoch: self.owner.runtime_epoch,
            config_revision,
            removed: config.is_none(),
            config: config.unwrap_or_default(),
        });
    }

    fn current(&self) -> Option<&SessionConfigOverlay> {
        self.overlay.as_ref().filter(|overlay| !overlay.removed)
    }
}

pub type ChoiceRecorder = Arc<dyn Fn(&RuntimeOwner, &[ConfigMutation]) + Send + Sync>;
pub type SnapshotRecorder = Arc<dyn Fn(&RuntimeOwner, &SessionConfig) + Send + Sync>;

#[derive(Default)]
pub struct ConfigChannel {
    entry: Mutex<Option<Entry>>,
    recorder: Mutex<Option<ChoiceRecorder>>,
    snapshot: Mutex<Option<SnapshotRecorder>>,
    changed: Condvar,
}

impl ConfigChannel {
    pub fn set_recorder(&self, recorder: ChoiceRecorder) {
        *lock(&self.recorder) = Some(recorder);
    }
    pub fn set_snapshot_recorder(&self, recorder: SnapshotRecorder) {
        *lock(&self.snapshot) = Some(recorder);
    }
    fn keep_snapshot(&self, owner: &RuntimeOwner, config: Option<SessionConfig>) {
        let recorder = lock(&self.snapshot).clone();
        if let Some((recorder, config)) = recorder.zip(config) {
            recorder(owner, &config);
        }
    }
    fn with<R>(&self, owner: &RuntimeOwner, act: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        let mut entry = lock(&self.entry);
        entry.as_mut().filter(|e| &e.owner == owner).map(act)
    }
    pub fn reserve(&self, owner: RuntimeOwner) {
        *lock(&self.entry) = Some(Entry {
            owner,
            live: false,
            overlay: None,
            restore_pending: true,
            new_session: false,
            restoring: false,
            hydration: restore_gate::Hydration::Done,
            held: Vec::new(),
        });
        self.changed.notify_all();
    }
    pub fn publish(&self, owner: &RuntimeOwner) {
        let snapshot = self.with(owner, |entry| {
            entry.live = true;
            entry.current().map(|overlay| overlay.config.clone())
        });
        self.keep_snapshot(owner, snapshot.flatten());
    }
    pub fn update(
        &self,
        owner: &RuntimeOwner,
        config: SessionConfig,
    ) -> Result<(), ConfigChannelError> {
        config.validate()?;
        let changed = self.with(owner, |entry| {
            let mut reported = Vec::new();
            let revision = match &entry.overlay {
                None => ConfigRevision::first(),
                Some(old) if old.removed || old.config == config => return Ok(None),
                Some(old) => {
                    if entry.live && entry.restoring {
                        reported = changes(&old.config, &config);
                        reported.retain(|value| !entry.held.iter().any(|h| same_target(h, value)));
                    }
                    old.config_revision.next()?
                }
            };
            let snapshot = entry.live.then(|| config.clone());
            entry.set_overlay(revision, Some(config));
            Ok::<_, ConfigChannelError>(Some((reported, snapshot)))
        });
        if let Some((reported, snapshot)) = changed.transpose()?.flatten() {
            let recorder = lock(&self.recorder).clone();
            if let Some(recorder) = recorder.filter(|_| !reported.is_empty()) {
                recorder(owner, &reported);
            }
            self.keep_snapshot(owner, snapshot);
        }
        Ok(())
    }
    pub fn mark_new_session(&self, owner: &RuntimeOwner) {
        self.with(owner, |entry| entry.new_session = true);
    }
    pub fn release(&self, owner: &RuntimeOwner, choice: &ConfigMutation) {
        self.with(owner, |entry| {
            entry.held.retain(|held| !same_target(held, choice));
        });
    }
    pub fn rearm_restore(&self, owner: &RuntimeOwner, hold: &[ConfigMutation]) {
        self.with(owner, |entry| {
            entry.restore_pending = true;
            for choice in hold {
                entry.held.retain(|held| !same_target(held, choice));
                entry.held.push(choice.clone());
            }
        });
    }
    pub fn snapshot(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay> {
        self.with(owner, |entry| entry.overlay.clone().filter(|_| entry.live))
            .flatten()
    }
    pub fn live_snapshot(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay> {
        self.snapshot(owner).filter(|overlay| !overlay.removed)
    }
    pub fn remove(&self, owner: &RuntimeOwner) -> Result<(), ConfigChannelError> {
        let removed = self.with(owner, |entry| {
            if let Some(overlay) = entry.current() {
                let revision = overlay.config_revision.next()?;
                entry.set_overlay(revision, None);
            }
            Ok(())
        });
        removed.unwrap_or(Ok(()))
    }
    pub fn validate(&self, intent: &ConfigIntent) -> Result<(), ConfigChannelError> {
        let overlay = self
            .live_snapshot(&intent.owner)
            .ok_or(ConfigChannelError::NoLiveSessionConfig)?;
        if overlay.config_revision != intent.expected_config_revision {
            return Err(ConfigChannelError::StaleRevision);
        }
        match &intent.mutation {
            ConfigMutation::Mode(mode) => overlay.config.validate_mode(mode.as_str())?,
            ConfigMutation::Option { config_id, value } => {
                overlay.config.validate_value(config_id.as_str(), value)?
            }
        }
        Ok(())
    }
    pub fn clear(&self, owner: &RuntimeOwner) {
        lock(&self.entry).take_if(|entry| &entry.owner == owner);
        self.changed.notify_all();
    }
    pub fn clear_all(&self) {
        *lock(&self.entry) = None;
        self.changed.notify_all();
    }
}
