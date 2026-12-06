use serde_json::json;

use crate::{
    wire_contract,
    wire_replay::{self, FixtureMapper, Replay},
};
use sage_binding_codex::{CodexRuntime, Platform, test_identity::MANAGED_CODEX_HOME};

#[test]
fn every_recorded_codex_transcript_projects_as_committed() {
    let scenarios = wire_replay::scenarios("codex");
    assert!(
        scenarios.iter().any(|name| name == "commands"),
        "{scenarios:?}"
    );
    for scenario in &scenarios {
        let mut records = wire_replay::load("codex", scenario);
        for record in &mut records {
            if let Some(home) = record.frame.pointer_mut("/result/codexHome") {
                *home = json!(MANAGED_CODEX_HOME);
            }
            if let Some(agent) = record.frame.pointer_mut("/result/userAgent")
                && let Some((product, rest)) = agent.as_str().and_then(|text| text.split_once('/'))
                && let Some((_, details)) = rest.split_once(' ')
                && let Some((platform, _)) = details.rsplit_once(" (")
            {
                *agent = json!(format!(
                    "{product}/{} {platform} (sage; {})",
                    sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION,
                    env!("CARGO_PKG_VERSION")
                ));
            }
        }
        let mut runtime = CodexRuntime::fixture(Platform::WindowsX86_64);
        let replay = Replay::run(
            &mut runtime,
            "session-codex-runtime",
            &records,
            &FixtureMapper,
        );
        wire_contract::assert_conforms("codex", scenario, &replay.transcript);
        wire_replay::assert_summary("codex", scenario, &replay.summary(&runtime));
    }
}
