use super::*;
use crate::{adapter::AdapterEvent, command_list::placement::NativeControl};

impl NativeRuntime {
    pub(super) fn follow_catalog_capabilities(&mut self, batch: Option<&AdapterBatch>) {
        let Some(capabilities) = self.catalog.as_mut() else {
            return;
        };
        let revision = self.inner.available_commands().revision();
        if !capabilities.settled(revision) {
            capabilities.observe(revision, self.inner.catalog_capabilities());
        }
        if batch.is_some_and(|batch| {
            (batch.events().iter()).any(|event| matches!(event, AdapterEvent::SessionReady { .. }))
        }) {
            capabilities.session_ready();
        }
    }

    pub(super) fn discover_catalog(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let commands = self.inner.available_commands();
        let result = if commands.take_refresh_request() {
            let result = self.inner.refresh_commands();
            if !matches!(
                result,
                Ok(Some(_)) | Err(AdapterRuntimeError::UnsupportedCommand)
            ) {
                commands.request_refresh();
            }
            result
        } else {
            self.inner.discover_commands()
        };
        self.publish_commands();
        result
    }

    pub(super) fn command_with_refresh(
        &mut self,
        command: AdapterCommand,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let commands = self.inner.available_commands();
        let mut reload = false;
        if let AdapterCommand::Prompt { prompt, .. } | AdapterCommand::Steer { prompt, .. } =
            &command
        {
            let capabilities = self.inner.capabilities();
            let offers =
                |has: fn(&CapabilitySnapshotV1) -> bool| capabilities.as_ref().is_some_and(has);
            if (!prompt.resources.0.is_empty() && !offers(|c| c.prompt_resources))
                || (!prompt.images.is_empty() && !offers(|c| c.prompt_images))
                || !prompt.action_admitted(capabilities.as_ref())
            {
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
            if let Some(revision) = prompt.command_revision {
                let listed = commands.command(revision, prompt.as_str())?;
                reload = listed.placement.control == Some(NativeControl::ReloadAddOns);
            }
        }
        let egress = self.inner.command(command)?;
        if reload {
            commands.refresh_after_turn();
        }
        Ok(egress)
    }

    pub(super) fn refresh_after_fork(&self, reply: Option<&crate::goal::NativeRpcReply>) {
        if matches!(reply, Some(crate::goal::NativeRpcReply::Forked(_))) {
            self.inner.available_commands().request_refresh();
        }
    }

    pub(super) fn follow_catalog_triggers(&self, batch: &AdapterBatch) {
        let commands = self.inner.available_commands();
        for event in batch.events() {
            if matches!(event, AdapterEvent::Turn { state, .. } if state.is_terminal()) {
                commands.turn_completed();
            }
        }
    }
}
