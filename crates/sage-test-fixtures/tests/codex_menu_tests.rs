#![cfg(feature = "fixture")]

use std::io::Cursor;

use sage_acp_core::adapter::ResourceMapper;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId},
    intent::{SafeResourceRef, UnavailableResourceReason},
};
use sage_binding_codex::{
    CodexAdapter, IncomingEvent, IngressDisposition,
    test_identity::{MANAGED_CODEX_HOME, user_agent},
};
use sage_test_fixtures::{WireState, execute_with_io};
use serde_json::json;

struct NoCodexResources;

impl ResourceMapper for NoCodexResources {
    fn map_existing(&self, _: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Foreign)
    }
}

#[test]
fn codex_adapter_projects_the_fixture_effort_catalog_page() {
    let mut state = WireState::new();
    let mut input = Cursor::new(concat!(
        r#"{"id":71,"method":"model/list","params":{"cursor":null}}"#,
        "\n"
    ));
    let mut output = Vec::new();
    for step in [
        json!({"op":"awaitClient","kind":"codexModelList"}),
        json!({"op":"emitKnownFrame","shape":"codexModelListEffortResult"}),
    ] {
        execute_with_io(&step, &mut state, &mut input, &mut output, &mut Vec::new()).unwrap();
    }
    let mut adapter = CodexAdapter::for_test(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("menu-session").unwrap(),
    );
    adapter.initialize(1).unwrap();
    adapter
        .ingest(
            &serde_json::to_vec(&json!({"id":1,"result":{
                "userAgent":user_agent("sage", "unknown"),
                "codexHome":MANAGED_CODEX_HOME,
                "platformFamily":"windows","platformOs":"windows"
            }}))
            .unwrap(),
            &NoCodexResources,
        )
        .unwrap();
    adapter.models(71, None).unwrap();
    let IngressDisposition::Events(events) = adapter.ingest(&output, &NoCodexResources).unwrap()
    else {
        panic!("expected projected models");
    };
    let [
        IncomingEvent::Models {
            models,
            next_cursor,
        },
    ] = events.as_slice()
    else {
        panic!("expected one catalog page");
    };
    assert_eq!(next_cursor, &None);
    assert_eq!(models.len(), 2);
    for (model, id, name, default) in [
        (&models[0], "fixture-model", "Synthetic replay", true),
        (
            &models[1],
            "fixture-model-fast",
            "Synthetic replay fast",
            false,
        ),
    ] {
        assert_eq!(model.id.as_str(), id);
        assert_eq!(model.name.as_str(), name);
        assert_eq!(model.is_default, default);
        assert_eq!(
            model
                .supported_efforts
                .iter()
                .map(|effort| effort.id.as_str())
                .collect::<Vec<_>>(),
            ["low", "medium", "high"]
        );
    }
}
