use super::{
    AdapterInboundEvent, EncodedItemPayload, ItemIngressCommand,
    adapter_batch::apply_adapter_inbound_batch,
    load_chat_page,
    test_fixtures::{batch, chat, migrated_fixture, project},
};
use crate::projection::{ItemContent, ToolPresentation};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload, SpillRef, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};

#[test]
fn v38_store_persists_and_projects_head_tail_and_spill_metadata_without_migration() {
    let mut fixture = migrated_fixture();
    let spill = SpillRef {
        digest: SafeText::new("digest", "a".repeat(64)).unwrap(),
        total_bytes: 5_242_880,
        lines: 61_404,
    };
    let payload = NormalizedPayload::ToolCall {
        category: ToolCategory::Execute,
        label: SafeText::new("label", "cargo test").unwrap(),
        input_summary: Some(SafeText::new("inputSummary", "cargo test --workspace").unwrap()),
        output_summary: Some(SafeText::new("outputSummary", "tail line\n").unwrap()),
        locations: Default::default(),
        command_activity: Default::default(),
        execution: ToolExecution {
            cwd: None,
            exit_code: Some(0),
            output_tail: Some(SafeText::new("outputTail", "tail line\n").unwrap()),
            output_truncated: true,
            task_lifecycle: None,
            mcp_server: None,
            progress: None,
            output_head: Some(Box::new(
                SafeText::new("outputHead", "head line\n").unwrap(),
            )),
            output_total_bytes: Some(5_242_880),
            output_omitted_bytes: Some(5_177_344),
            output_omitted_lines: Some(61_204),
            output_spill: Some(Box::new(spill.clone())),
        },
    };
    let encoded = EncodedItemPayload::encode(&payload).unwrap();
    let digest = encoded.digest().to_owned();
    let cmd = ItemIngressCommand {
        encoded_payload: Some(encoded),
        project_id: fixture.owner.project_id.clone(),
        chat_id: fixture.owner.chat_id.clone(),
        session_id: fixture.owner.session_id.clone(),
        turn_id: fixture.owner.turn_id.clone(),
        runtime_epoch: fixture.owner.runtime_epoch,
        external_item_id: ExternalId::new("external", "exec-head-tail").unwrap(),
        activity_id: None,
        payload,
        payload_digest: digest,
        lifecycle: ItemLifecycle::Completed,
        tool_state: Some(ToolState::Completed),
        now_millis: 12,
    };

    apply_adapter_inbound_batch(
        &mut fixture.connection,
        batch(&fixture.owner, vec![AdapterInboundEvent::Item(cmd)]),
    )
    .unwrap();

    let page = load_chat_page(&fixture.connection, project(), chat(), None).unwrap();
    let tool = page
        .turns
        .as_slice()
        .iter()
        .flat_map(|turn| turn.items.as_slice())
        .find_map(|item| match &item.content {
            ItemContent::ToolCall { presentation, .. } => Some(presentation),
            _ => None,
        })
        .expect("projected tool call");

    match tool {
        ToolPresentation::Execute {
            output_head,
            output_total_bytes,
            output_omitted_bytes,
            output_omitted_lines,
            output_spill,
            output_truncated,
            ..
        } => {
            assert!(*output_truncated);
            assert_eq!(
                output_head.as_ref().map(SafeText::as_str),
                Some("head line\n")
            );
            assert_eq!(*output_total_bytes, Some(5_242_880));
            assert_eq!(*output_omitted_bytes, Some(5_177_344));
            assert_eq!(*output_omitted_lines, Some(61_204));
            assert_eq!(output_spill.as_ref(), Some(&spill));
        }
        other => panic!("expected Execute presentation, got: {other:?}"),
    }
}
