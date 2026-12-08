use sage_acp_core::ChoiceRecorder;
use sage_acp_protocol::{
    contract::BoundedVec,
    scheduler::RuntimeOwner,
    session_config::{
        ConfigMutation, ConfigOption, ConfigValue, SessionConfig, reported::current_value,
    },
};
use sage_acp_store::{
    NoticeReason, SessionConfigNotice,
    load_stored_session_config_choices as load_session_config_choices,
    remember_start_session_config_choice, replace_session_config_if_stored, session_config_choice,
    store_session_config_choice,
};

use super::AcpService;

fn model_notice(
    config: &SessionConfig,
    saved: &ConfigMutation,
    current: &ConfigMutation,
    reason: NoticeReason,
) -> Option<SessionConfigNotice> {
    let (
        ConfigMutation::Option {
            config_id,
            value: ConfigValue::Select { value: saved },
        },
        ConfigMutation::Option {
            value: ConfigValue::Select { value: current },
            ..
        },
    ) = (saved, current)
    else {
        return None;
    };
    config
        .config_options
        .as_slice()
        .iter()
        .find(|option| &option.id == config_id)
        .filter(|option| option.category.as_ref().map(|c| c.as_str()) == Some("model"))?;
    Some(SessionConfigNotice {
        config_id: config_id.clone(),
        saved: saved.clone(),
        current: current.clone(),
        reason,
    })
}

pub(super) fn remember(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
    choice: &ConfigMutation,
) {
    let stored = store_session_config_choice(
        database,
        &owner.session_id,
        choice,
        sage_core::time::now_millis(),
        false,
    );
    if let Err(error) = stored {
        tracing::warn!(?error, "session config choice was not stored");
    }
}

impl AcpService {
    pub fn remember_start_choice(
        &self,
        session: &sage_acp_protocol::contract::SageAgentSessionId,
        choice: &ConfigMutation,
        offered: &ConfigOption,
    ) -> bool {
        let shown = BoundedVec::new("configOptions", vec![offered.clone()])
            .ok()
            .map(|config_options| SessionConfig {
                config_options,
                ..SessionConfig::default()
            });
        remember_start_session_config_choice(
            &self.database,
            session,
            choice,
            shown.as_ref(),
            sage_core::time::now_millis(),
        )
        .inspect_err(|error| tracing::warn!(?error, "starting config choice was not stored"))
        .unwrap_or(false)
    }

    pub(in crate::service) fn launch_choices(
        &self,
        session: &sage_acp_protocol::contract::SageAgentSessionId,
    ) -> Vec<ConfigMutation> {
        load_session_config_choices(&self.database, session)
            .inspect_err(|error| tracing::warn!(?error, "stored session config was not read"))
            .unwrap_or_default()
    }

    pub(in crate::service) fn session_config_recorder(&self) -> ChoiceRecorder {
        let database = self.database.clone();
        std::sync::Arc::new(move |owner: &RuntimeOwner, reported: &[ConfigMutation]| {
            for choice in reported {
                remember(&database, owner, choice);
            }
        })
    }

    pub(super) fn remember_config_choice(&self, owner: &RuntimeOwner, choice: &ConfigMutation) {
        remember(&self.database, owner, choice);
    }

    fn replace_stored(
        &self,
        owner: &RuntimeOwner,
        expected: &ConfigMutation,
        new: Option<&ConfigMutation>,
        notice: Option<&SessionConfigNotice>,
    ) -> bool {
        replace_session_config_if_stored(
            &self.database,
            &owner.session_id,
            expected,
            new,
            notice,
            sage_core::time::now_millis(),
        )
        .inspect_err(|error| tracing::warn!(?error, "session config choice was not stored"))
        .unwrap_or(false)
    }

    pub(super) fn confirm_restored(&self, owner: &RuntimeOwner, choice: &ConfigMutation) {
        self.replace_stored(owner, choice, Some(choice), None);
    }

    pub(super) fn fall_back(
        &self,
        owner: &RuntimeOwner,
        config: &SessionConfig,
        choice: &ConfigMutation,
        reason: NoticeReason,
    ) {
        let current = current_value(config, choice);
        let notice = current
            .as_ref()
            .and_then(|current| model_notice(config, choice, current, reason));
        if self.replace_stored(owner, choice, current.as_ref(), notice.as_ref()) && notice.is_some()
        {
            tracing::warn!(
                ?reason,
                "the saved model is not in use; the session keeps its own"
            );
        }
    }

    pub(super) fn still_stored(&self, owner: &RuntimeOwner, choice: &ConfigMutation) -> bool {
        session_config_choice(&self.database, &owner.session_id, choice)
            .inspect_err(|error| tracing::warn!(?error, "stored session config was not read"))
            .ok()
            .flatten()
            .as_ref()
            == Some(choice)
    }
}
