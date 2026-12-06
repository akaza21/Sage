use super::*;
use crate::{adapter::AdapterEvent, command_list::placement::NativeControl};

impl<T, C> NativeRuntime<T, C> {
    pub(super) fn follow_catalog_capabilities(&mut self, batch: Option<&AdapterBatch>)
    where
        C: CatalogLane,
    {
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

    pub(super) fn publish_commands(&self) {
        if let Some((owner, channel)) = &self.channels.commands {
            channel.update(owner, self.inner.available_commands());
        }
    }

    pub(super) fn publish_mcp(&self) {
        if let Some((owner, channel)) = &self.mcp {
            channel.update(owner, self.inner.mcp_revision());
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
        if let Some((owner, channel)) = &self.channels.commands {
            channel.update(owner, commands);
        }
        result
    }

    pub(super) fn command_with_refresh(
        &mut self,
        command: AdapterCommand,
    ) -> Result<AdapterEgress, AdapterRuntimeError>
    where
        T: TitleLane,
        C: CatalogLane,
    {
        if let AdapterCommand::Prompt { prompt, .. } | AdapterCommand::Steer { prompt, .. } =
            &command
            && ((!prompt.resources.0.is_empty()
                && !self.capabilities().is_some_and(|c| c.prompt_resources))
                || (!prompt.images.is_empty()
                    && !self.capabilities().is_some_and(|c| c.prompt_images))
                || !prompt.action_admitted(self.capabilities().as_ref()))
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let commands = self.inner.available_commands();
        if let AdapterCommand::Prompt { prompt, .. } | AdapterCommand::Steer { prompt, .. } =
            &command
            && let Some(revision) = prompt.command_revision
        {
            commands.validate(revision, prompt.as_str())?;
        }
        let reload = match &command {
            AdapterCommand::Prompt { prompt, .. } | AdapterCommand::Steer { prompt, .. } => prompt
                .command_revision
                .and_then(|revision| commands.command(revision, prompt.as_str()).ok())
                .is_some_and(|command| {
                    command.placement.control == Some(NativeControl::ReloadAddOns)
                }),
            _ => false,
        };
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
            if let AdapterEvent::Turn { state, .. } = event
                && state.is_terminal()
            {
                commands.turn_completed();
            }
        }
    }
}
