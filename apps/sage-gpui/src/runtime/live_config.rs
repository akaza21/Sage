use std::time::Duration;

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{
    ConfigId, ConfigIntent, ConfigKind, ConfigMutation, ConfigOption, ConfigValue, SessionConfig,
    SessionConfigOverlay,
};
use sage_core::error::{AppError, AppResult};

use super::RuntimeInner;

pub(super) const SETTING_POLLS: usize = 80;

pub(super) enum Offer<'a> {
    Option(&'a ConfigOption),
    Unreported,
    Missing,
}

pub(super) enum Choice {
    Current,
    NotOffered,
    Change(ConfigMutation),
}

pub(super) fn wanted(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

pub(super) fn offer(config: &SessionConfig, is_key: fn(&str) -> bool) -> Offer<'_> {
    let found = config.config_options.as_slice().iter().find(|option| {
        let category = option.category.as_ref();
        category.is_some_and(|category| is_key(category.as_str())) || is_key(option.id.as_str())
    });
    let mut unreported = config.unreported.as_slice().iter();
    match found {
        Some(option) => Offer::Option(option),
        None if unreported.any(|id| is_key(id.as_str())) => Offer::Unreported,
        None => Offer::Missing,
    }
}

pub(super) fn choose(config: &SessionConfig, option: &ConfigOption, target: &str) -> Choice {
    if let ConfigKind::Select { current_value, .. } = &option.kind
        && current_value.as_str() == target
    {
        return Choice::Current;
    }
    let Ok(value) = ConfigId::new("value", target) else {
        return Choice::NotOffered;
    };
    let value = ConfigValue::Select { value };
    if config.validate_value(option.id.as_str(), &value).is_err() {
        return Choice::NotOffered;
    }
    Choice::Change(ConfigMutation::Option {
        config_id: option.id.clone(),
        value,
    })
}

pub(super) async fn poll<T>(polls: usize, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..polls {
        if let Some(found) = check() {
            return Some(found);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    None
}

impl RuntimeInner {
    pub(super) fn live_config(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay> {
        let overlay = self.acp.live_session_config(owner);
        overlay.filter(|overlay| !overlay.removed)
    }

    pub(super) async fn change_setting(
        &self,
        owner: &RuntimeOwner,
        overlay: &SessionConfigOverlay,
        mutation: ConfigMutation,
        (setting, timed_out): (&str, String),
        applied: impl Fn(&SessionConfig) -> bool,
    ) -> AppResult<()> {
        self.acp
            .configure_session(ConfigIntent {
                owner: owner.clone(),
                expected_config_revision: overlay.config_revision,
                mutation,
            })
            .map_err(|e| AppError::InvalidRequest(format!("set {setting} failed: {e:?}")))?;
        let applied = || self.live_config(owner).filter(|live| applied(&live.config));
        let reported = poll(SETTING_POLLS, applied).await;
        reported
            .map(drop)
            .ok_or(AppError::InvalidRequest(timed_out))
    }
}
