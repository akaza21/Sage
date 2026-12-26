use super::{
    CodexRuntime,
    support::{effort_option, effort_select, map_adapter, model_option, one, thread_config},
};
use crate::{incoming::ModelDescriptor, request::RequestKind, turn_policy::TurnSettings};
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterModel, AdapterRuntimeError, NativeRpcReply,
    OrAdapterError, Prompt,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{BoundedVec, RequiredText},
    intent::{ModelId, PageCursor},
    session_config::{
        ConfigId, ConfigIntent, ConfigMutation, ConfigOption, ConfigValue, ConfirmedModel,
        SessionConfig,
    },
};
use sage_core::limits::LIMITS;

type EffortId = RequiredText<512>;

#[derive(Debug, Default)]
pub(super) struct ModelState {
    catalog: Vec<ModelDescriptor>,
    pub(super) selected: Option<ModelId>,
    reported: Option<ModelId>,
    choice: Option<ModelId>,
    effort: Option<EffortId>,
    starting_effort: Option<EffortId>,
    requested: bool,
    pub(super) idle_only: bool,
    entries: usize,
    bytes: usize,
    next_cursor: Option<PageCursor>,
    pages_seen: u64,
    pub(super) config: Option<SessionConfig>,
}

impl ModelState {
    fn extend(&mut self, page: Vec<ModelDescriptor>) {
        for model in page {
            if self.catalog.len() >= LIMITS.wire.models_or_config_entries as usize {
                return;
            }
            if self.find(model.id.as_str()).is_none() {
                self.catalog.push(model);
            }
        }
    }

    pub(super) fn find(&self, id: &str) -> Option<&ModelDescriptor> {
        self.catalog.iter().find(|model| model.id.as_str() == id)
    }

    fn selected_model(&self) -> Option<&ModelDescriptor> {
        self.find(self.selected.as_ref()?.as_str())
    }

    fn confirmed(&self) -> Option<&ModelDescriptor> {
        self.selected_model()
            .filter(|_| self.reported == self.selected)
    }

    pub(super) fn reported_name(&self) -> Option<String> {
        self.reported
            .as_ref()
            .map(|model| model.as_str().to_owned())
    }

    fn all_pages_seen(&self) -> bool {
        self.pages_seen >= LIMITS.codex.model_catalog_pages
    }
}

impl ModelDescriptor {
    pub(super) fn effort(&self, id: &str) -> Option<&EffortId> {
        let mut levels = self.supported_efforts.iter().map(|level| &level.id);
        levels.find(|level| level.as_str() == id)
    }

    fn offers(&self, effort: &EffortId) -> bool {
        self.effort(effort.as_str()).is_some()
    }

    pub(super) fn offered_default(&self) -> Option<&EffortId> {
        self.effort(self.default_effort.as_ref()?.as_str())
    }
}

impl CodexRuntime {
    pub(super) fn discard_invalid_model_page(
        &mut self,
        id: u64,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.inner.fork_pending() == Some(id) {
            self.inner.complete_fork(id).map_err(map_adapter)?;
            self.native_rpc_reply = Some(NativeRpcReply::TooLarge);
            return one(AdapterEvent::IgnoredLate);
        }
        if self.inner.pending_kind(id) != Some(RequestKind::Models) {
            return Err(AdapterRuntimeError::Frame);
        }
        self.inner.take_pending(id);
        self.models.next_cursor = None;
        one(AdapterEvent::IgnoredLate)
    }

    pub(super) fn reset_session_model(&mut self, model: Option<ModelId>) {
        self.models = ModelState {
            selected: model,
            starting_effort: self.launch_effort.clone(),
            ..Default::default()
        };
    }

    pub(super) fn bind_launch_effort(&mut self, choices: &[ConfigMutation]) {
        self.launch_effort = choices.iter().find_map(|choice| match choice {
            ConfigMutation::Option {
                config_id,
                value: ConfigValue::Select { value },
            } if config_id.as_str() == EFFORT_CONFIG_ID => {
                EffortId::new("effort", value.as_str()).ok()
            }
            _ => None,
        });
    }

    pub(super) fn adopt_ready_settings(
        &mut self,
        model: Option<ModelId>,
        reported: Option<EffortId>,
    ) {
        self.adopt_reported_settings(model, reported);
        self.settle_launch_effort();
    }

    fn settle_launch_effort(&mut self) {
        if self.models.confirmed().is_none() {
            return;
        }
        let level = self.models.starting_effort.take();
        let model = self.models.confirmed();
        let level = level.filter(|level| model.is_some_and(|model| model.offers(level)));
        if level.is_some() && self.models.effort.is_none() {
            self.models.effort = level;
            self.refresh_model_config();
        }
    }

    pub(super) fn catalogue_pending(&self) -> bool {
        self.inner.awaits(RequestKind::Models)
    }

    pub(super) fn adopt_reported_settings(
        &mut self,
        model: Option<ModelId>,
        effort: Option<EffortId>,
    ) {
        let models = &mut self.models;
        if effort.is_some() {
            models.starting_effort = None;
        }
        if model.is_some() {
            if models.selected != model {
                models.effort = None;
            }
            models.choice = None;
            models.selected.clone_from(&model);
        }
        models.reported = model;
        let kept = (models.effort.take())
            .filter(|effort| (models.selected_model()).is_none_or(|model| model.offers(effort)));
        models.effort = effort.or(kept);
        self.refresh_model_config();
    }

    pub(super) fn refresh_model_config(&mut self) {
        let model = self.models.confirmed();
        let reported = self.models.reported.as_ref();
        let effort = self.models.effort.as_ref();
        let runs = effort.or(model.and_then(ModelDescriptor::offered_default));
        let catalogue_read =
            self.models.pages_seen > 0 || (self.models.requested && !self.catalogue_pending());
        let efforts =
            (model.zip(runs)).and_then(|(model, effort)| effort_option(model, effort.as_str()));
        let listed =
            (reported.filter(|_| catalogue_read)).map(|id| model_option(&self.models.catalog, id));
        let confirmed_model = reported.map(|id| ConfirmedModel {
            id: id.clone(),
            name: model.map(|model| model.name.clone()),
        });
        let known = confirmed_model.is_some() || effort.is_some();
        let mut config = thread_config(
            SessionConfig {
                confirmed_model,
                confirmed_effort: effort.cloned(),
                ..Default::default()
            },
            efforts.into_iter().chain(listed),
        );
        let unlisted = reported.is_some() && model.is_none();
        let undecided =
            runs.is_none() && model.is_some_and(|model| !model.supported_efforts.is_empty());
        let unreported = [
            (MODEL_CONFIG_ID, reported.is_some() && !catalogue_read),
            (EFFORT_CONFIG_ID, unlisted || undecided),
        ]
        .into_iter()
        .filter(|(_, unreported)| *unreported)
        .map(|(id, _)| ConfigId::new("configId", id))
        .collect::<Result<Vec<_>, _>>()
        .expect("fixed option ids");
        config.unreported = BoundedVec::new("unreported", unreported).expect("two options at most");
        self.models.config =
            (known || !config.config_options.as_slice().is_empty()).then_some(config);
    }

    pub(super) fn configure_thread(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<(), AdapterRuntimeError> {
        if intent.owner.session_id != *self.inner.session_id()
            || intent.owner.runtime_epoch != self.inner.runtime_epoch()
            || self.inner.has_active_turn()
        {
            return Err(AdapterRuntimeError::Operation);
        }
        let ConfigMutation::Option {
            config_id,
            value: config_value @ ConfigValue::Select { value: selected },
        } = &intent.mutation
        else {
            return Err(AdapterRuntimeError::Operation);
        };
        let config = self.models.config.as_ref().or_operation()?;
        config
            .validate_value(config_id.as_str(), config_value)
            .or_operation()?;
        match config_id.as_str() {
            MODEL_CONFIG_ID => self.apply_model(selected.as_str()),
            EFFORT_CONFIG_ID => {
                let model = self.models.selected_model().or_operation()?;
                let level = model.effort(selected.as_str()).or_operation()?;
                self.models.effort = Some(level.clone());
                self.refresh_model_config();
                Ok(())
            }
            _ => Err(AdapterRuntimeError::Operation),
        }
    }

    fn apply_model(&mut self, id: &str) -> Result<(), AdapterRuntimeError> {
        let Some(model) = self.models.find(id) else {
            let current = self.models.reported.as_ref();
            return (current.is_some_and(|model| model.as_str() == id))
                .then_some(())
                .or_operation();
        };
        let effort = (self.models.effort.as_ref())
            .filter(|effort| model.offers(effort))
            .or(model.offered_default())
            .or(model.supported_efforts.first().map(|effort| &effort.id))
            .cloned();
        let id = Some(model.id.clone());
        self.models.effort = effort;
        self.models.choice.clone_from(&id);
        self.models.reported.clone_from(&id);
        self.models.selected = id;
        self.refresh_model_config();
        Ok(())
    }

    pub(super) fn prompt_request(
        &mut self,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
        access_mode: SessionAccessMode,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let model = self.models.choice.clone();
        let effort = self.models.effort.clone();
        let thread_model = self.models.reported.clone();
        let settings = TurnSettings {
            model: model.as_ref(),
            effort: effort.as_ref(),
            thread_model: thread_model.as_ref(),
            collaboration: None,
        };
        self.request(|adapter, id| {
            adapter.prompt_with_settings(id, prompt, client_message_id, access_mode, settings)
        })
    }

    pub(super) fn request_model_config(&mut self) -> Option<AdapterEgress> {
        if self.models.requested {
            return self.request_next_model_page();
        }
        let egress = self.request(|adapter, id| adapter.models(id, None)).ok()?;
        self.models.requested = true;
        Some(egress)
    }

    pub(super) fn model_page_command(
        &mut self,
        cursor: Option<&PageCursor>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.models.idle_only || self.models.all_pages_seen() {
            return Err(AdapterRuntimeError::Operation);
        }
        let egress = self.request(|adapter, id| adapter.models(id, cursor))?;
        self.models.requested = true;
        self.models.next_cursor = None;
        Ok(egress)
    }

    fn request_next_model_page(&mut self) -> Option<AdapterEgress> {
        if self.models.all_pages_seen() {
            return None;
        }
        let cursor = self.models.next_cursor.take()?;
        self.request(|adapter, id| adapter.models(id, Some(&cursor)))
            .ok()
    }

    pub(super) fn apply_model_page(
        &mut self,
        page: Vec<ModelDescriptor>,
        next_cursor: Option<PageCursor>,
    ) -> (AdapterEvent, Option<AdapterEgress>) {
        let models: Vec<_> = (page.iter())
            .map(|model| AdapterModel {
                id: model.id.clone(),
                name: model.name.clone(),
                is_default: model.is_default,
            })
            .collect();
        let entries = self.models.entries.saturating_add(models.len());
        let bytes = (models.iter()).try_fold(self.models.bytes, |total, model| {
            total.checked_add(model.actual_bytes()?)
        });
        let bytes = bytes.filter(|bytes| {
            *bytes <= LIMITS.wire.models_or_config_bytes as usize
                && entries <= LIMITS.wire.models_or_config_entries as usize
        });
        let Some(bytes) = bytes else {
            self.models.next_cursor = None;
            return (AdapterEvent::IgnoredLate, None);
        };
        self.models.entries = entries;
        self.models.bytes = bytes;
        self.models.next_cursor.clone_from(&next_cursor);
        self.models.pages_seen += 1;
        self.models.extend(page);
        self.refresh_model_config();
        self.settle_launch_effort();
        if self.models.idle_only {
            return (AdapterEvent::IgnoredLate, None);
        }
        let egress = (self.inner.has_bound_thread())
            .then(|| self.request_next_model_page())
            .flatten();
        let event = AdapterEvent::Models {
            models,
            next_cursor,
        };
        (event, egress)
    }
}

pub(super) const EFFORT_CONFIG_ID: &str = "effort";
const MODEL_CONFIG_ID: &str = "model";

pub fn launch_effort_option(
    model: &sage_domain::harness::ModelOption,
    effort: &str,
) -> Option<ConfigOption> {
    if !model.lists_effort(effort) {
        return None;
    }
    let levels = model.effort_levels.iter().flatten();
    serde_json::from_value(effort_select(
        levels.map(|level| (level.as_str(), None)),
        effort,
    ))
    .ok()
}
