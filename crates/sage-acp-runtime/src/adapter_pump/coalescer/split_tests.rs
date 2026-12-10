use super::*;
use crate::adapter_pump::events::TurnScope;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, SafeResourceLocation, ToolCategory,
        ToolExecution,
    },
};

fn test_scope(chat_id: &str) -> TurnScope {
    TurnScope {
        project_id: SageProjectId::parse("p").unwrap(),
        chat_id: SageChatId::parse(chat_id).unwrap(),
        session_id: SageAgentSessionId::parse("s").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        turn_id: SageTurnId::parse("t").unwrap(),
        binding_digest: "a".repeat(64),
    }
}

fn streaming_tool_fact(chat_id: &str, external_id: &str, out: &str) -> NormalizedFact {
    let payload = NormalizedPayload::ToolCall {
        category: ToolCategory::Execute,
        label: SafeText::new("label", "cargo test").unwrap(),
        input_summary: None,
        output_summary: Some(SafeText::new("outputSummary", out.to_owned()).unwrap()),
        locations: Default::default(),
        command_activity: Default::default(),
        execution: ToolExecution::default(),
    };
    let bytes = super::super::payload::payload_estimate_bytes(&payload).unwrap();
    NormalizedFact::new(
        DurableAdapterEvent::Item {
            scope: test_scope(chat_id),
            external_item_id: ExternalId::new("item", external_id).unwrap(),
            lifecycle: ItemLifecycle::Streaming,
            tool_state: Some(ToolState::InProgress),
            payload,
            payload_digest: String::new(),
            encoded_payload: None,
            now_millis: 1_000,
        },
        bytes,
    )
}

fn streaming_text_fact(chat_id: &str, external_id: &str, text: &str) -> NormalizedFact {
    let payload = NormalizedPayload::Text {
        text: SafeText::new("text", text.to_owned()).unwrap(),
    };
    let bytes = super::super::payload::payload_estimate_bytes(&payload).unwrap();
    NormalizedFact::new(
        DurableAdapterEvent::Item {
            scope: test_scope(chat_id),
            external_item_id: ExternalId::new("item", external_id).unwrap(),
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
            payload_digest: String::new(),
            encoded_payload: None,
            now_millis: 1_000,
        },
        bytes,
    )
}

#[test]
fn visible_tool_output_streaming_throttles_to_250ms_while_text_stays_50ms() {
    let chat_id = "pr7-visible-chat";
    assert!(sage_acp_core::visibility::is_chat_visible(chat_id));

    let mut pending = PendingIngress::new();
    pending
        .push(
            vec![streaming_tool_fact(chat_id, "tool-1", "line 1\n")],
            64,
            1_000,
        )
        .unwrap();
    assert!(matches!(
        pending.state(1_050),
        DeferredIngressState::Pending { .. }
    ));
    assert!(matches!(
        pending.state(1_249),
        DeferredIngressState::Pending { .. }
    ));
    assert!(matches!(
        pending.state(1_250),
        DeferredIngressState::FlushNeeded { .. }
    ));

    // Adding a visible streaming text item restores the 50 ms cadence immediately.
    pending
        .push(
            vec![streaming_text_fact(chat_id, "text-1", "hello")],
            32,
            1_010,
        )
        .unwrap();
    assert!(matches!(
        pending.state(1_050),
        DeferredIngressState::FlushNeeded { .. }
    ));
}

#[test]
fn coalescer_splits_over_4mib_preserving_atomic_file_pairs() {
    let mut pending = PendingIngress::new();
    let escaped = "\"".repeat(115_000);
    let mut facts = Vec::new();
    for idx in 0..18 {
        facts.push(streaming_text_fact(
            "chat-split",
            &format!("item-{idx}"),
            &escaped,
        ));
    }
    let old_text = "old\n".repeat(40_000);
    let new_text = "new\n".repeat(40_000);
    let diff_id = ExternalId::new("item", "diff-pair").unwrap();
    let diff_payload = NormalizedPayload::file_admitted(
        FileChangeFacts {
            resource: SafeResourceLocation::Unavailable {
                label: SafeText::new("label", "src/main.rs").unwrap(),
                display_resource: None,
                reason: sage_acp_protocol::intent::UnavailableResourceReason::Foreign,
            },
            summary: SafeText::new("summary", "Updated src/main.rs").unwrap(),
            additions: Some(1),
            deletions: Some(1),
            operation: FileChangeOperation::Updated,
        },
        0,
        (old_text.len() as u64, new_text.len() as u64),
        "b".repeat(64),
    );
    let diff_bytes = super::super::payload::payload_estimate_bytes(&diff_payload).unwrap();
    facts.push(NormalizedFact::new(
        DurableAdapterEvent::Item {
            scope: test_scope("chat-split"),
            external_item_id: diff_id.clone(),
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: diff_payload,
            payload_digest: String::new(),
            encoded_payload: None,
            now_millis: 1_000,
        },
        diff_bytes,
    ));
    let pair_bytes = old_text.len() + new_text.len();
    facts.push(NormalizedFact::new(
        DurableAdapterEvent::FilePair {
            scope: test_scope("chat-split"),
            external_item_id: diff_id,
            old_text,
            new_text,
            now_millis: 1_000,
        },
        pair_bytes,
    ));

    let total_input = facts.len();
    pending.push(facts, 1024, 1_000).unwrap();

    let mut chunks = Vec::new();
    while !pending.is_empty() {
        let (chunk, actual) = pending.take().unwrap();
        assert!(!chunk.is_empty());
        assert!(actual >= 1);
        chunks.push(chunk);
    }
    assert!(
        chunks.len() >= 2,
        "expected >4 MiB batch to split across chunks"
    );
    let drained_total: usize = chunks.iter().map(Vec::len).sum();
    assert_eq!(drained_total, total_input);

    // Verify FileChangeDiff { pair_available: true } and its FilePair stayed adjacent in one chunk.
    let mut found_pair = false;
    for chunk in &chunks {
        for (idx, event) in chunk.iter().enumerate() {
            if matches!(
                event,
                DurableAdapterEvent::Item {
                    payload: NormalizedPayload::FileChangeDiff {
                        pair_available: true,
                        ..
                    },
                    ..
                }
            ) {
                assert!(
                    matches!(
                        chunk.get(idx + 1),
                        Some(DurableAdapterEvent::FilePair { .. })
                    ),
                    "FileChangeDiff and FilePair must stay adjacent in the same split chunk"
                );
                found_pair = true;
            }
        }
    }
    assert!(found_pair);
}
