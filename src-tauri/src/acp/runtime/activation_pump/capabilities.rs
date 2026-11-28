use sage_acp_protocol::{contract::SchemaVersionV1, intent::CapabilitySnapshotV1};
use sage_core::limits::LIMITS;

use super::ActivationPumpError;

pub(crate) fn intersect(
    curated: &CapabilitySnapshotV1,
    advertised: &CapabilitySnapshotV1,
    policy: &CapabilitySnapshotV1,
) -> Result<CapabilitySnapshotV1, ActivationPumpError> {
    if curated.schema_version != SchemaVersionV1
        || advertised.schema_version != SchemaVersionV1
        || policy.schema_version != SchemaVersionV1
        || advertised.protocol_version.as_str() == "pending"
    {
        return Err(ActivationPumpError::Intent);
    }
    if curated.protocol_version != advertised.protocol_version
        || advertised.protocol_version != policy.protocol_version
    {
        return Err(ActivationPumpError::RefusedVersion(
            advertised.protocol_version.clone(),
        ));
    }
    let extension = match (
        &curated.multi_root_extension_schema_id,
        &advertised.multi_root_extension_schema_id,
        &policy.multi_root_extension_schema_id,
    ) {
        (Some(a), Some(b), Some(c)) if a == b && b == c => Some(a.clone()),
        _ => None,
    };
    let value = CapabilitySnapshotV1 {
        schema_version: SchemaVersionV1,
        protocol_version: advertised.protocol_version.clone(),
        new_session: curated.new_session && advertised.new_session && policy.new_session,
        resume_session: curated.resume_session
            && advertised.resume_session
            && policy.resume_session,
        load_session: curated.load_session && advertised.load_session && policy.load_session,
        close_session: curated.close_session && advertised.close_session && policy.close_session,
        prompt: curated.prompt && advertised.prompt && policy.prompt,
        prompt_resources: curated.prompt_resources
            && advertised.prompt_resources
            && policy.prompt_resources,
        prompt_images: curated.prompt_images && advertised.prompt_images && policy.prompt_images,
        cancel: curated.cancel && advertised.cancel && policy.cancel,
        rewind: curated
            .rewind
            .intersect(advertised.rewind)
            .intersect(policy.rewind),
        native_session_compact: curated.native_session_compact
            && advertised.native_session_compact
            && policy.native_session_compact,
        native_session_import: curated.native_session_import
            && advertised.native_session_import
            && policy.native_session_import,
        native_review: curated.native_review && advertised.native_review && policy.native_review,
        background_task_output_read: curated.background_task_output_read
            && advertised.background_task_output_read
            && policy.background_task_output_read,
        native_background_terminals: curated.native_background_terminals
            && advertised.native_background_terminals
            && policy.native_background_terminals,
        goal: curated
            .goal
            .intersect(advertised.goal)
            .intersect(policy.goal),
        active_turn_steer: curated.active_turn_steer
            && advertised.active_turn_steer
            && policy.active_turn_steer,
        child_conversation_projection: curated.child_conversation_projection
            && advertised.child_conversation_projection
            && policy.child_conversation_projection,
        child_transcript_read: curated.child_transcript_read
            && advertised.child_transcript_read
            && policy.child_transcript_read,
        permission_reject_reason: curated.permission_reject_reason
            && advertised.permission_reject_reason
            && policy.permission_reject_reason,
        model_change_during_turn: curated.model_change_during_turn
            && advertised.model_change_during_turn
            && policy.model_change_during_turn,
        collaboration_event_projection: curated.collaboration_event_projection
            && advertised.collaboration_event_projection
            && policy.collaboration_event_projection,
        multi_root_extension_schema_id: extension,
        model_count: advertised
            .model_count
            .min(curated.model_count)
            .min(policy.model_count),
        config_count: advertised
            .config_count
            .min(curated.config_count)
            .min(policy.config_count),
    };
    let bytes = serde_json::to_vec(&value).map_err(|_| ActivationPumpError::Capacity)?;
    if bytes.len() > LIMITS.wire.capability_metadata_bytes as usize {
        return Err(ActivationPumpError::Capacity);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use sage_acp_protocol::{
        contract::{RequiredText, SchemaVersionV1},
        intent::CapabilitySnapshotV1,
    };

    use super::intersect;
    use crate::acp::runtime::ActivationPumpError;

    fn snapshot(version: &str) -> CapabilitySnapshotV1 {
        CapabilitySnapshotV1 {
            schema_version: SchemaVersionV1,
            protocol_version: RequiredText::new("protocolVersion", version).unwrap(),
            new_session: true,
            resume_session: true,
            load_session: true,
            close_session: true,
            prompt: true,
            cancel: true,
            rewind: sage_acp_protocol::intent::RewindCapability::latest_fork(false),
            native_session_compact: false,
            native_session_import: false,
            native_review: false,
            native_background_terminals: false,
            background_task_output_read: false,
            goal: Default::default(),
            active_turn_steer: false,
            child_conversation_projection: false,
            child_transcript_read: false,
            permission_reject_reason: false,
            model_change_during_turn: false,
            collaboration_event_projection: false,
            multi_root_extension_schema_id: None,
            model_count: 0,
            prompt_resources: false,
            prompt_images: false,
            config_count: 0,
        }
    }

    #[test]
    fn a_refused_version_retains_the_exact_advertised_value() {
        assert!(matches!(
            intersect(&snapshot("acp-1"), &snapshot("acp-9"), &snapshot("acp-1")),
            Err(ActivationPumpError::RefusedVersion(observed)) if observed.as_str() == "acp-9"
        ));
    }
}
