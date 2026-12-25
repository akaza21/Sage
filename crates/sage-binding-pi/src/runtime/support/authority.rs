use sage_acp_core::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, OrAdapterError, ResourceMapper,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};

use super::{
    super::{DenyIntent, DenyStage, PiRuntime},
    identity::external,
    tool_output::tool_start_payload,
};

impl PiRuntime {
    pub(super) fn block_authority(
        &mut self,
        external_id: String,
        tool: String,
        resources: &dyn ResourceMapper,
    ) -> Result<(Option<AdapterEvent>, Option<AdapterEgress>), AdapterRuntimeError> {
        let id = external("piItemId", external_id)?;
        let mut payload = tool_start_payload(tool, None, None, None, resources)?;
        if let NormalizedPayload::ToolCall { output_summary, .. } = &mut payload {
            *output_summary = Some(
                SafeText::new(
                    "toolOutput",
                    "Pi attempted unapproved authority; blocked and abort requested",
                )
                .or_frame()?,
            );
        }
        self.deny = Some(DenyIntent {
            request_id: id.clone(),
            command_id: String::new(),
            stage: DenyStage::Prepared,
            releases: false,
        });
        let event = self.item(
            id,
            ItemLifecycle::Cancelled,
            Some(ToolState::Declined),
            payload,
        )?;
        Ok((Some(event), self.mandatory_abort()?))
    }
}
