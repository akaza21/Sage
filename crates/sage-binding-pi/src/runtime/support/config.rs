use super::super::{PiRuntime, ThinkingRequest};
use crate::Request;
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, HarnessAdapter, OrAdapterError};
use sage_acp_protocol::{
    contract::BoundedVec,
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigValue, SessionConfig},
};
use serde_json::{Value, json};

const MODEL: &str = "pi.model";
pub(crate) const THINKING: &str = "pi.thinking";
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
                let model = self.listed_model(value.as_str()).or_operation()?;
                let asked = (model.provider.clone(), model.id.clone());
                if asked.0.is_empty() {
                    return Err(AdapterRuntimeError::Frame);
                }
                let fields = json!({"provider": asked.0, "modelId": asked.1});
                let egress = self.send(Request::SetModel, fields)?;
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

    pub(in crate::runtime) fn model_session_config(&self) -> Option<SessionConfig> {
        if !self.initialized || self.available_models.is_empty() {
            return None;
        }
        let current = self.current_model.as_ref()?;
        let models = self.available_models.iter();
        let models = models
            .map(|model| Some(json!({"value": model.key()?, "name": model.label(4096)})))
            .collect::<Option<Vec<_>>>()?;
        let thinking = self
            .current_thinking
            .as_ref()
            .filter(|level| self.available_thinking.contains(level))
            .map(|level| thinking_select(&self.available_thinking, level));
        let hydrating = self.refresh_thinking_after_model
            || self.thinking_request.is_some()
            || (self.current_model()).is_some_and(|model| model.effort_levels.is_some());
        let unreported = thinking.is_none() && !self.thinking_hydration_failed && hydrating;
        let mut options = vec![select(MODEL, "Model", "model", current, models)];
        options.extend(thinking);
        options.extend(self.auto_compaction.map(|enabled| {
            json!({
                "id": AUTO_COMPACTION,
                "name": "Auto-compact",
                "description": "Summarize older context when it is nearly full",
                "type": "boolean",
                "currentValue": enabled
            })
        }));
        let mut config = SessionConfig::from_wire(&json!({"configOptions": options}), true).ok()?;
        if unreported {
            let ids = [THINKING, "effort"].map(|id| ConfigId::new("configId", id).ok());
            config.unreported =
                BoundedVec::new("unreported", ids.into_iter().flatten().collect()).ok()?;
        }
        Some(config)
    }
}

fn select(id: &str, name: &str, category: &str, current: &str, options: Vec<Value>) -> Value {
    json!({
        "id": id,
        "name": name,
        "category": category,
        "type": "select",
        "currentValue": current,
        "options": options
    })
}

pub(crate) fn thinking_select(levels: &[String], current: &str) -> Value {
    let options = levels.iter();
    let options = options.map(|level| json!({"value": level, "name": level}));
    select(THINKING, "Thinking", "effort", current, options.collect())
}
