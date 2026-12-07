use sage_acp_core::ChoiceRecorder;
use sage_acp_protocol::{
    contract::BoundedVec,
    scheduler::RuntimeOwner,
    session_config::{
        ConfigMutation, ConfigOption, ConfigValue, SessionConfig, reported::current_value,
    },
};
use sage_acp_store::{
    NoticeReason, SessionConfigNotice, clear_session_config_notice, load_session_config_choices,
    record_session_config_choice, replace_session_config_if_stored, seed_session_config_snapshot,
    session_config_choice,
};
use sage_db::error::SqliteResultExt;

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
    let stored = database.write_connection().and_then(|mut connection| {
        let transaction = connection.transaction().db()?;
        clear_session_config_notice(&transaction, &owner.session_id, choice).db()?;
        record_session_config_choice(
            &transaction,
            &owner.session_id,
            choice,
            sage_core::time::now_millis(),
        )
        .db()?;
        transaction.commit().db()
    });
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
        self.database
            .write_connection()
            .and_then(|mut connection| {
                let transaction = connection.transaction().db()?;
                if session_config_choice(&transaction, session, choice)
                    .db()?
                    .is_some()
                {
                    return Ok(true);
                }
                let now = sage_core::time::now_millis();
                let written =
                    record_session_config_choice(&transaction, session, choice, now).db()?;
                if written && let Some(shown) = &shown {
                    seed_session_config_snapshot(&transaction, session, shown, now).db()?;
                }
                transaction.commit().db()?;
                Ok(written)
            })
            .inspect_err(|error| tracing::warn!(?error, "starting config choice was not stored"))
            .unwrap_or(false)
    }

    pub(in crate::service) fn launch_choices(
        &self,
        session: &sage_acp_protocol::contract::SageAgentSessionId,
    ) -> Vec<ConfigMutation> {
        load_session_config_choices(&self.database.connection(), session)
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
        let replaced = self.database.write_connection().and_then(|mut connection| {
            replace_session_config_if_stored(
                &mut connection,
                &owner.session_id,
                expected,
                new,
                notice,
                sage_core::time::now_millis(),
            )
            .db()
        });
        replaced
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
        session_config_choice(&self.database.connection(), &owner.session_id, choice)
            .inspect_err(|error| tracing::warn!(?error, "stored session config was not read"))
            .ok()
            .flatten()
            .as_ref()
            == Some(choice)
    }
}
