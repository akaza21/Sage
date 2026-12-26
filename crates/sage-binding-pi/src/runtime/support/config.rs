use super::super::{PiRuntime, ThinkingRequest};
use super::identity::model_key;
use crate::Request;
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, HarnessAdapter, OrAdapterError};
use sage_acp_protocol::session_config::{ConfigIntent, ConfigMutation, ConfigValue};
use serde_json::json;

const MODEL: &str = "pi.model";
const THINKING: &str = "pi.thinking";
const AUTO_COMPACTION: &str = "pi.autoCompaction";

impl PiRuntime {
    pub(crate) fn begin_thinking_discovery(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if !self.refresh_thinking_after_model || !self.may_refresh() {
            return Ok(None);
        }
        let egress = self.ask(Request::ThinkingLevels)?;
        self.thinking_request = Some(ThinkingRequest {
            command_id: self.command_id(&egress)?,
            session: self.external_session.clone(),
        });
        Ok(Some(egress))
    }

    pub(in crate::runtime) fn may_refresh(&self) -> bool {
        !self.poisoned
            && self.initialized
            && self.external_session.is_some()
            && self.thinking_request.is_none()
            && self.fork.is_none()
    }

    pub(in crate::runtime) fn configure_session(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.poisoned
            || !self.initialized
            || self.external_session.is_none()
            || self.active_turn.is_some()
            || self.config_pending()
            || intent.owner.session_id != self.session_id
            || intent.owner.runtime_epoch != self.runtime_epoch
        {
            return Err(AdapterRuntimeError::Operation);
        }
        let ConfigMutation::Option { config_id, value } = &intent.mutation else {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        };
        self.model_session_config()
            .or_operation()?
            .validate_value(config_id.as_str(), value)
            .or_operation()?;
        match (config_id.as_str(), value) {
            (MODEL, ConfigValue::Select { value }) => {
                let model = self
                    .available_models
                    .iter()
                    .find(|model| model_key(model).ok().as_deref() == Some(value.as_str()))
                    .or_operation()?;
                let asked = (model.provider.clone(), model.id.clone());
                if asked.0.is_empty() {
                    return Err(AdapterRuntimeError::Frame);
                }
                let egress = self.send(
                    Request::SetModel,
                    json!({"provider": asked.0, "modelId": asked.1}),
                )?;
                self.model_request = Some(asked);
                self.model_disagreed = false;
                Ok(egress)
            }
            (THINKING, ConfigValue::Select { value }) => self.send(
                Request::SetThinkingLevel(value.as_str().to_owned()),
                json!({"level": value.as_str()}),
            ),
            (AUTO_COMPACTION, ConfigValue::Boolean { value }) => self.send(
                Request::SetAutoCompaction(*value),
                json!({"enabled": value}),
            ),
            _ => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    pub(in crate::runtime) fn model_session_config(
        &self,
    ) -> Option<sage_acp_protocol::session_config::SessionConfig> {
        if !self.initialized || self.available_models.is_empty() {
            return None;
        }
        let current = self.current_model.as_ref()?;
        let options = self
            .available_models
            .iter()
            .map(|model| {
                let value = model_key(model).ok()?;
                let name = if model.name.len() <= 4096 {
                    &model.name
                } else {
                    &model.id
                };
                Some(json!({"value":value,"name":name}))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut config_options = vec![json!({
            "id":MODEL,
            "name":"Model",
            "category":"model",
            "type":"select",
            "currentValue":current,
            "options":options
        })];
        let mut thinking_reported = false;
        if let Some(thinking) = self.current_thinking.as_ref().filter(|thinking| {
            self.available_thinking
                .iter()
                .any(|level| level == *thinking)
        }) {
            let options = self
                .available_thinking
                .iter()
                .map(|level| json!({"value":level,"name":level}))
                .collect::<Vec<_>>();
            config_options.push(json!({
                "id":THINKING,
                "name":"Thinking",
                "category":"effort",
                "type":"select",
                "currentValue":thinking,
                "options":options
            }));
            thinking_reported = true;
        }

        if let Some(enabled) = self.auto_compaction {
            config_options.push(json!({
                "id":AUTO_COMPACTION,
                "name":"Auto-compact",
                "description":"Summarize older context when it is nearly full",
                "type":"boolean",
                "currentValue":enabled
            }));
        }
        let mut config = sage_acp_protocol::session_config::SessionConfig::from_wire(
            &json!({"configOptions":config_options}),
            true,
        )
        .ok()?;
        let current_supports_thinking = self.available_models.iter().any(|model| {
            model_key(model).ok().as_deref() == Some(current.as_str())
                && model.effort_levels.is_some()
        });
        if !thinking_reported
            && !self.thinking_hydration_failed
            && (self.refresh_thinking_after_model
                || self.thinking_request.is_some()
                || current_supports_thinking)
            && let (Ok(id), Ok(cat)) = (
                sage_acp_protocol::session_config::ConfigId::new("configId", THINKING),
                sage_acp_protocol::session_config::ConfigId::new("configId", "effort"),
            )
        {
            config.unreported =
                sage_acp_protocol::contract::BoundedVec::new("unreported", vec![id, cat])
                    .unwrap_or_default();
        }
        Some(config)
    }
}
