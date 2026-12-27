use sage_acp_core::Prompt;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{ClientIntentId, ProjectGeneration, ProjectionRevision},
};
use sage_acp_runtime::HostPromptIntent;
use sage_acp_store::PrepareTurnCommand;
use sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID;
use sage_binding_codex::CODEX_BINDING_ID;
use sage_binding_pi::native_admission::PI_BINDING_ID;

use crate::{
    service::AcpService,
    test_support::turn_undo_fixture::{CAPABILITIES, Fixture},
};

fn stopped_answer(binding: &str) -> Fixture {
    let fixture = Fixture::new(binding, CAPABILITIES);
    fixture.ended_turn("first", 0, "cancelled");
    fixture.user_prompt("first", &Prompt::new("prompt", "List facts").unwrap());
    fixture.answer("first", 1, "completed", "I will count.");
    fixture.answer("first", 2, "cancelled", "1. Water is wet.");
    fixture
}

fn next_message(fixture: &Fixture) -> String {
    let intent = HostPromptIntent {
        command: PrepareTurnCommand {
            owner: fixture.owner(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::new(),
            prompt: Prompt::new("prompt", "How many?").unwrap(),
            now_millis: 100,
        },
        access_mode: SessionAccessMode::ReadOnly,
    };
    let sent = |intent: HostPromptIntent| Ok::<_, ()>(intent.command.prompt.as_str().to_owned());
    AcpService::new(fixture.database.clone())
        .unwrap()
        .dispatch_with_subagent_updates(intent, sent)
        .unwrap()
}

#[test]
fn an_agent_that_forgets_a_stopped_answer_is_told_it_once() {
    for binding in [CODEX_BINDING_ID, PI_BINDING_ID] {
        let fixture = stopped_answer(binding);
        fixture.run();
        let sent = next_message(&fixture);
        assert!(sent.contains("Assistant: 1. Water is wet."), "{sent}");
        assert!(!sent.contains("I will count."), "{sent}");
        assert!(sent.ends_with("How many?"), "{sent}");

        fixture.turn("second", 1);
        assert_eq!(next_message(&fixture), "How many?");
    }
}

#[test]
fn a_stopped_answer_is_not_told_when_the_agent_has_it_or_it_was_undone() {
    assert_eq!(
        next_message(&stopped_answer(CLAUDE_SDK_BINDING_ID)),
        "How many?"
    );

    let undone = stopped_answer(CODEX_BINDING_ID);
    undone.undo_reverted("first");
    assert_eq!(next_message(&undone), "How many?");
}
