use super::*;
use crate::acp::bindings::adapter::ResourceMapper;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId},
    intent::{NormalizedPlanState, SafeResourceRef, UnavailableResourceReason},
};
use serde_json::json;

struct NoopMapper;
impl ResourceMapper for NoopMapper {
    fn map_existing(&self, _path: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Missing)
    }
}

#[test]
fn repeated_plans_reuse_one_stable_id_and_thoughts_close_before_tools() {
    let mut translator = SdkTranslator::default();
    translator.begin_prompt("turn-1");
    let session = SageAgentSessionId::parse("session-plan-test").unwrap();
    let ext_session = ExternalId::new("extSession", "ext-s1").unwrap();
    let turn_id = ExternalId::new("extTurn", "turn-1").unwrap();
    let client_msg = RequiredText::new("clientMsg", "msg-1").unwrap();
    let ids = TurnIds {
        binding_digest: [0_u8; 32],
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        session_id: &session,
        external_session_id: &ext_session,
        turn: Some((&turn_id, &client_msg)),
    };

    let mut out = Vec::new();
    translator
        .translate_thought("First thought".into(), &ids, &mut out)
        .unwrap();
    translator
        .translate_tool_start(
            "toolu_1".into(),
            "Read".into(),
            json!({"file_path": "/w/a.rs"}),
            &ids,
            &NoopMapper,
            &mut out,
        )
        .unwrap();
    let thought_closed = out.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::Item {
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::ThoughtSummary { .. },
                ..
            }
        )
    });
    assert!(thought_closed, "thought should close before tool start");

    translator
        .translate_thought("Second thought".into(), &ids, &mut out)
        .unwrap();
    let thought_ids: std::collections::BTreeSet<String> = out
        .iter()
        .filter_map(|ev| match ev {
            AdapterEvent::Item {
                id,
                payload: NormalizedPayload::ThoughtSummary { .. },
                ..
            } => Some(id.external_id.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(
        thought_ids.len(),
        2,
        "distinct thoughts across tool boundary"
    );

    for step in 1..=6 {
        let entry = NormalizedPlanEntry {
            label: SafeText::new("planEntry", format!("Step {step}")).unwrap(),
            state: NormalizedPlanState::InProgress,
        };
        translator
            .translate_plan(vec![entry], &ids, &mut out)
            .unwrap();
    }
    let plan_ids: std::collections::BTreeSet<String> = out
        .iter()
        .filter_map(|ev| match ev {
            AdapterEvent::Item {
                id,
                payload: NormalizedPayload::PlanEntries { .. },
                ..
            } => Some(id.external_id.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(plan_ids.len(), 1, "one stable plan id per turn");
}
