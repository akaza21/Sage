//! Live session config inspection, option selection, and mutation polling.

use std::sync::Arc;
use std::time::Duration;

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{
    Choice as OfferedChoice, Choices, ConfigId, ConfigIntent, ConfigKind, ConfigMutation,
    ConfigOption, ConfigValue, SessionConfig, SessionConfigOverlay,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;
use sage_host_protocol::event::HostEvent;

use crate::local_engine::{EngineInner, LocalHostEngine};

impl LocalHostEngine {
    pub(crate) fn chat_changed(&self, project_id: &str, chat_id: &str) {
        self.emit(sage_host_protocol::event::HostEvent::ProjectionChanged {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        });
    }

    pub(crate) fn subthreads_changed(&self, project_id: String, parent_chat_id: String) {
        self.emit(sage_host_protocol::event::HostEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        });
    }

    pub(crate) fn report_failure(&self, message: String) {
        self.emit(sage_host_protocol::event::HostEvent::Toast {
            message,
            is_error: true,
        });
    }

    pub(crate) fn fresh_page(
        &self,
        project_id: &sage_acp_protocol::contract::SageProjectId,
        chat_id: &sage_acp_protocol::contract::SageChatId,
    ) -> AppResult<sage_acp_store::AcpChatPage> {
        self.inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(crate::acp_session::invalid_request)
    }

    pub(crate) fn harness_of(
        &self,
        binding_id: &str,
    ) -> Option<sage_domain::harness::HarnessDefinition> {
        self.harness_definitions()
            .into_iter()
            .find(|harness| harness.binding_id.as_deref() == Some(binding_id))
    }
}

pub(crate) const SETTING_POLLS: usize = 80;

pub(crate) enum Offer<'a> {
    Option(&'a ConfigOption),
    Unreported,
    Missing,
}

pub(crate) enum Choice {
    Current,
    NotOffered,
    Change(ConfigMutation),
}

pub(crate) fn wanted(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

pub(crate) fn wanted_model(model: Option<&str>) -> Option<&str> {
    wanted(model).filter(|model| *model != ModelOption::AGENTS_OWN)
}

pub(crate) fn offer(config: &SessionConfig, is_key: fn(&str) -> bool) -> Offer<'_> {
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

pub(crate) fn choose(config: &SessionConfig, option: &ConfigOption, target: &str) -> Choice {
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

pub(crate) async fn poll<T>(polls: usize, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..polls {
        if let Some(found) = check() {
            return Some(found);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    None
}

fn reported_models(config: &SessionConfig) -> Vec<ModelOption> {
    let Offer::Option(ConfigOption {
        kind: ConfigKind::Select { options, .. },
        ..
    }) = offer(config, |key| key == "model")
    else {
        return Vec::new();
    };
    let choices: Vec<&OfferedChoice> = match options {
        Choices::Flat(choices) => choices.as_slice().iter().collect(),
        Choices::Grouped(groups) => (groups.as_slice().iter())
            .flat_map(|group| group.options.as_slice())
            .collect(),
    };
    let named = choices.into_iter().map(|choice| ModelOption {
        id: choice.value.as_str().to_owned(),
        name: choice.name.as_str().to_owned(),
        is_default: Some(false),
        ..ModelOption::agents_own()
    });
    std::iter::once(ModelOption::agents_own())
        .chain(named)
        .collect()
}

impl LocalHostEngine {
    pub(crate) fn spawn_record_reported_models(&self, owner: RuntimeOwner, binding_id: &str) {
        let Some(harness) = self.harness_of(binding_id) else {
            return;
        };
        let weak = Arc::downgrade(&self.inner);
        self.inner.tokio.spawn(async move {
            let recorded = || weak.upgrade()?.record_reported_models(&owner, &harness.id);
            poll(SETTING_POLLS, recorded).await
        });
    }
}

impl EngineInner {
    pub(crate) fn key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    fn record_reported_models(&self, owner: &RuntimeOwner, harness_id: &str) -> Option<()> {
        let live = self.live_config(owner)?;
        let models = reported_models(&live.config);
        if models.is_empty() {
            return None;
        }
        let now = sage_core::time::now_millis();
        let saved = (self.settings).remember_harness_models(harness_id, &models, now);
        if let Err(error) = saved {
            tracing::warn!(%error, harness_id, "reported models are not remembered");
        }
        let harness_id = harness_id.to_owned();
        (self.emit)(HostEvent::HarnessModelsReady { harness_id, models });
        Some(())
    }

    pub(crate) fn live_config(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay> {
        let overlay = self.acp.live_session_config(owner);
        overlay.filter(|overlay| !overlay.removed)
    }

    pub(crate) async fn change_setting(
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
