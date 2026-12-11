use std::time::{Duration, Instant};

use sage_acp_protocol::{
    scheduler::RuntimeOwner,
    session_config::{
        ConfigIntent, ConfigMutation, SessionConfig, SessionConfigOverlay, reported::current_value,
    },
};
use sage_acp_runtime::HostError;
use sage_acp_store::{
    NoticeReason, load_stored_session_config_choices as load_session_config_choices,
};
use sage_core::limits::LIMITS;

use super::AcpService;
use crate::service::registry::access::governs_session_modes;

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Keep,
    Apply,
    Fallback(ConfigMutation),
    Forget,
    Hold,
}

fn step(config: &SessionConfig, stored: &ConfigMutation) -> Step {
    let Some(current) = current_value(config, stored) else {
        return match stored {
            ConfigMutation::Option { config_id, .. }
                if config.unreported.as_slice().contains(config_id) =>
            {
                Step::Hold
            }
            _ => Step::Forget,
        };
    };
    let offered = match stored {
        ConfigMutation::Mode(mode) => config.validate_mode(mode.as_str()),
        ConfigMutation::Option { config_id, value } => {
            config.validate_value(config_id.as_str(), value)
        }
    }
    .is_ok();
    if !offered {
        Step::Fallback(current)
    } else if &current == stored {
        Step::Keep
    } else {
        Step::Apply
    }
}

fn priority(config: &SessionConfig, choice: &ConfigMutation) -> u8 {
    let ConfigMutation::Option { config_id, .. } = choice else {
        return 0;
    };
    let category = config
        .config_options
        .as_slice()
        .iter()
        .find(|option| &option.id == config_id)
        .and_then(|option| option.category.as_ref());
    match category.map(|category| category.as_str()) {
        Some("mode") => 0,
        Some("model") => 1,
        _ => 2,
    }
}

fn ready(config: &SessionConfig, stored: &[ConfigMutation]) -> bool {
    let options = !config.config_options.as_slice().is_empty();
    let modes = config.modes.is_some();
    (modes || options)
        && stored.iter().all(|choice| match choice {
            ConfigMutation::Mode(_) => modes,
            ConfigMutation::Option { .. } => options,
        })
}

fn send_deadline() -> Instant {
    Instant::now() + Duration::from_millis(LIMITS.deadlines_ms.ordinary_rpc)
}

fn needs_recovery(error: &HostError) -> bool {
    matches!(
        error,
        HostError::Unavailable
            | HostError::Closed
            | HostError::Deadline
            | HostError::DeliveryUnknown
            | HostError::RecoveryRequired
    )
}

impl AcpService {
    pub(crate) fn restore_session_config(&self, owner: &RuntimeOwner) -> Result<(), HostError> {
        let budget = Instant::now() + Duration::from_millis(LIMITS.deadlines_ms.ordinary_rpc);
        if let Some(lane) = self.lane_for(owner)
            && load_session_config_choices(&self.database, &owner.session_id)
                .is_ok_and(|stored| !stored.is_empty())
        {
            lane.runtime.config.wait_while_hydrating(owner, budget);
        }
        self.restore_until(owner, || Instant::now() >= budget)
    }

    pub(super) fn restore_until(
        &self,
        owner: &RuntimeOwner,
        mut out_of_time: impl FnMut() -> bool,
    ) -> Result<(), HostError> {
        let Some(lane) = self.lane_for(owner) else {
            return Ok(());
        };
        let config = &lane.runtime.config;
        let mut stored = match load_session_config_choices(&self.database, &owner.session_id) {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(?error, "stored session config choices were not read");
                return Ok(());
            }
        };
        let Some((mut overlay, new_session)) =
            config.take_restore(owner, &stored, |reported| ready(reported, &stored))
        else {
            return Ok(());
        };
        let mut unfinished = Unfinished {
            config,
            owner,
            finished: false,
        };
        let governed = self.access_governs_modes(owner);
        if governed {
            stored.retain(|choice| {
                let mode = overlay.config.changes_mode(choice);
                if mode {
                    config.release(owner, choice);
                }
                !mode
            });
        }
        if new_session
            && !governed
            && !stored
                .iter()
                .any(|choice| matches!(choice, ConfigMutation::Mode(_)))
            && let Some(modes) = &overlay.config.modes
        {
            self.remember_config_choice(
                owner,
                &ConfigMutation::Mode(modes.current_mode_id.clone()),
            );
        }
        stored.sort_by_key(|choice| priority(&overlay.config, choice));
        let mut held_back = false;
        for choice in stored {
            match step(&overlay.config, &choice) {
                Step::Keep => {}
                Step::Hold => {
                    held_back = true;
                    continue;
                }
                Step::Forget | Step::Fallback(_) => self.fall_back(
                    owner,
                    &config
                        .live_snapshot(owner)
                        .unwrap_or_else(|| overlay.clone())
                        .config,
                    &choice,
                    NoticeReason::NotOffered,
                ),
                Step::Apply if !self.still_stored(owner, &choice) => {}
                Step::Apply => {
                    if out_of_time() {
                        tracing::warn!(
                            "session config restore ran out of time; finishing before the next prompt"
                        );
                        return Ok(());
                    }
                    match self.apply_stored(owner, &overlay, &choice)? {
                        Applied::Sent(latest) => overlay = *latest,
                        Applied::Deferred | Applied::Gone => return Ok(()),
                    }
                }
            }
            config.release(owner, &choice);
        }
        unfinished.finished = !held_back;
        Ok(())
    }

    fn access_governs_modes(&self, owner: &RuntimeOwner) -> bool {
        sage_acp_store::session_binding_id(&self.database, owner.session_id.as_str())
            .ok()
            .flatten()
            .and_then(|binding| governs_session_modes(self.binding_registry(), &binding))
            .unwrap_or(true)
    }

    fn apply_stored(
        &self,
        owner: &RuntimeOwner,
        overlay: &SessionConfigOverlay,
        choice: &ConfigMutation,
    ) -> Result<Applied, HostError> {
        let Some(lane) = self.lane_for(owner) else {
            return Ok(Applied::Gone);
        };
        let apply = |revision| {
            self.send_config(
                ConfigIntent {
                    owner: owner.clone(),
                    expected_config_revision: revision,
                    mutation: choice.clone(),
                },
                Some(send_deadline()),
                true,
            )
        };
        let mut result = apply(overlay.config_revision);
        if result == Err(HostError::Intent) {
            let Some(latest) = lane.runtime.config.live_snapshot(owner) else {
                return Ok(Applied::Gone);
            };
            if !self.still_stored(owner, choice) {
                return Ok(Applied::Sent(Box::new(latest)));
            }
            result = match step(&latest.config, choice) {
                Step::Apply => apply(latest.config_revision),
                Step::Keep => Ok(()),
                Step::Hold => return Ok(Applied::Deferred),
                Step::Forget | Step::Fallback(_) => Err(HostError::ConfigMutationRejected),
            };
        }
        match &result {
            Ok(()) | Err(HostError::ConfigMutationRejected) => {}
            Err(error) if needs_recovery(error) => return Err(error.clone()),
            Err(error) => {
                tracing::warn!(?error, "session config restore deferred");
                return Ok(Applied::Deferred);
            }
        }
        let Some(latest) = lane.runtime.config.live_snapshot(owner) else {
            return Ok(Applied::Gone);
        };
        if result == Err(HostError::ConfigMutationRejected) {
            self.fall_back(owner, &latest.config, choice, NoticeReason::Rejected);
        }
        Ok(Applied::Sent(Box::new(latest)))
    }
}

enum Applied {
    Sent(Box<SessionConfigOverlay>),
    Deferred,
    Gone,
}

struct Unfinished<'a> {
    config: &'a sage_acp_core::ConfigChannel,
    owner: &'a RuntimeOwner,
    finished: bool,
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.config.rearm_restore(self.owner, &[]);
        }
    }
}
