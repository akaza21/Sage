use super::*;
use crate::acp::core::{adapter::AdapterEvent, command_list::placement::NativeControl};

/// The live command catalog: its WebView channel, the revision a picked command
/// must match, and the events that ask the binding to re-read it.
impl NativeRuntime {
    /// Re-reads what the harness advertises once its catalog revision moves,
    /// so a stored capability never lags the catalog the menu shows.
    /// A batch that readied the session lets a change held back by its
    /// activation go out with the next frame, once the activation committed.
    pub(super) fn follow_catalog_capabilities(&mut self, batch: Option<&AdapterBatch>) {
        let Some(capabilities) = self.6.as_mut() else {
            return;
        };
        let revision = self.0.available_commands().revision();
        if !capabilities.settled(revision) {
            capabilities.observe(revision, self.0.catalog_capabilities());
        }
        if batch.is_some_and(|batch| {
            (batch.events().iter()).any(|event| matches!(event, AdapterEvent::SessionReady { .. }))
        }) {
            capabilities.session_ready();
        }
    }

    pub(super) fn publish_commands(&self) {
        if let Some((owner, channel)) = &self.3 {
            channel.update(owner, self.0.available_commands());
        }
    }

    pub(super) fn publish_mcp(&self) {
        if let Some((owner, channel)) = &self.7 {
            channel.update(owner, self.0.mcp_revision());
        }
    }

    pub(super) fn discover_catalog(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let commands = self.0.available_commands();
        let result = if commands.take_refresh_request() {
            let result = self.0.refresh_commands();
            // An unsent refresh stays asked for until the next discovery: a
            // read already out may predate the change. A harness that cannot
            // refresh never will.
            if !matches!(
                result,
                Ok(Some(_)) | Err(AdapterRuntimeError::UnsupportedCommand)
            ) {
                commands.request_refresh();
            }
            result
        } else {
            self.0.discover_commands()
        };
        if let Some((owner, channel)) = &self.3 {
            channel.update(owner, commands);
        }
        result
    }

    /// Sends a prompt only when its picked command belongs to the current
    /// catalog revision, and re-reads the catalog after a reload command.
    pub(super) fn command_with_refresh(
        &mut self,
        command: AdapterCommand,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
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
        let commands = self.0.available_commands();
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
        let egress = self.0.command(command)?;
        if reload {
            commands.refresh_after_turn();
        }
        Ok(egress)
    }

    pub(super) fn refresh_after_fork(
        &self,
        reply: Option<&crate::acp::core::goal::NativeRpcReply>,
    ) {
        if matches!(
            reply,
            Some(crate::acp::core::goal::NativeRpcReply::Forked(_))
        ) {
            self.0.available_commands().request_refresh();
        }
    }

    pub(super) fn follow_catalog_triggers(&self, batch: &AdapterBatch) {
        let commands = self.0.available_commands();
        for event in batch.events() {
            if let AdapterEvent::Turn { state, .. } = event
                && state.is_terminal()
            {
                commands.turn_completed();
            }
        }
    }
}
