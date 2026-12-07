use super::*;
use crate::service::{
    AcpService, PermissionDecisionIntent, admit_permission_request, service_with_pending_requests,
};
use sage_acp_core::adapter::AdapterEgress;
use sage_acp_protocol::{
    access_mode::SessionAccessMode, intent::NormalizedPayload, permissions::PermissionDecision,
};
use sage_binding_pi::bridge::Refusal;
use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
};

type Replies = Rc<RefCell<VecDeque<u8>>>;

const ANSWER: &str = "A note written on the question card.";

struct Card {
    service: AcpService,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    forwarded: Arc<Mutex<Vec<AdapterCommand>>>,
}

impl Card {
    fn new() -> Self {
        let forwarded = Arc::new(Mutex::new(Vec::new()));
        let (service, owner) = service_with_pending_requests(Arc::clone(&forwarded));
        Self {
            service,
            owner,
            forwarded,
        }
    }

    fn decide(
        &self,
        request_id: &str,
        payload: &NormalizedPayload,
        decision: PermissionDecision,
    ) -> AdapterCommand {
        admit_permission_request(&self.service, &self.owner, request_id, payload);
        self.service
            .resolve_permission_decision(PermissionDecisionIntent {
                project_id: self.owner.project_id.clone(),
                chat_id: self.owner.chat_id.clone(),
                session_id: self.owner.session_id.clone(),
                turn_id: sage_acp_protocol::contract::SageTurnId::parse("turn-permission").unwrap(),
                runtime_epoch: self.owner.runtime_epoch,
                request_id: SageServerRequestId::parse(request_id).unwrap(),
                decision: decision.clone(),
            })
            .unwrap_or_else(|error| panic!("the card cannot answer {decision:?}: {error:?}"));
        self.forwarded
            .lock()
            .unwrap()
            .pop()
            .expect("forwarded decision")
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        let _ = self.service.shutdown_blocking();
    }
}

struct Sage<'a> {
    journey: &'a mut Journey,
    card: Card,
    replies: Replies,
    decision: PermissionDecision,
    line: Vec<u8>,
    cards: usize,
    tool_errors: Vec<(bool, String)>,
    events: Vec<AdapterEvent>,
}

fn queue(replies: &Replies, runtime: &mut PiRuntime, egress: AdapterEgress) {
    let mut bytes = serde_json::to_vec(&deliver(runtime, egress)).unwrap();
    bytes.push(b'\n');
    replies.borrow_mut().extend(bytes);
}

impl Sage<'_> {
    fn ingest(&mut self, value: Value) {
        if value["type"] == "tool_execution_end" {
            self.tool_errors.push((
                value["isError"] == true,
                value["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            ));
        }
        let mapper = FileMapper(self.journey.root.clone());
        let runtime = &mut self.journey.runtime;
        let (events, egress) = runtime
            .ingest(&frame(value.clone()), &mapper)
            .unwrap()
            .into_parts();
        for reply in egress {
            queue(&self.replies, runtime, reply);
        }
        let requested = events.iter().find_map(|event| match event {
            AdapterEvent::PermissionRequest { payload, .. } => Some(payload),
            _ => None,
        });
        if let Some(payload) = requested {
            self.cards += 1;
            let asks = matches!(
                payload,
                NormalizedPayload::PermissionRequest {
                    user_input: Some(_),
                    ..
                }
            );
            let decision = if asks {
                PermissionDecision::Answer(
                    serde_json::from_value(json!([{"questionId":"answer","text":ANSWER}])).unwrap(),
                )
            } else {
                self.decision.clone()
            };
            let command =
                self.card
                    .decide(value["id"].as_str().unwrap(), payload, decision.clone());
            let answer = runtime.command(command).unwrap();
            if decision == PermissionDecision::DENY {
                runtime.commit_mandatory_egress(answer.token()).unwrap();
            }
            queue(&self.replies, runtime, answer);
        }
        self.events.extend(events);
    }
}

impl io::Write for Sage<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.line);
                self.ingest(serde_json::from_slice(&line).unwrap());
            } else {
                self.line.push(byte);
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Child(Replies);

impl io::Read for Child {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut replies = self.0.borrow_mut();
        let count = buffer.len().min(replies.len());
        for (slot, byte) in buffer.iter_mut().zip(replies.drain(..count)) {
            *slot = byte;
        }
        Ok(count)
    }
}

struct Outcome {
    journey: Journey,
    cards: usize,
    events: Vec<AdapterEvent>,
    tool_errors: Vec<(bool, String)>,
}

fn replay(case: &str, decision: PermissionDecision) -> Outcome {
    let root = sage_test_support::temp_dir::TestTempDir::new("sage-pi-journey");
    let mut journey =
        Journey::new_in(root.path(), SessionAccessMode::WorkspaceWrite).with_guard(Box::new(root));
    std::fs::create_dir(journey.root.join("src")).unwrap();
    std::fs::write(
        journey.root.join("src").join("example.ts"),
        "export const example = 1;\n",
    )
    .unwrap();
    let replies = Replies::default();
    let mut sage = Sage {
        journey: &mut journey,
        card: Card::new(),
        replies: Rc::clone(&replies),
        decision,
        line: Vec::new(),
        cards: 0,
        tool_errors: Vec::new(),
        events: Vec::new(),
    };
    let steps = sage_test_fixtures::pi_journey_steps_for_test(case);

    let started = steps
        .iter()
        .position(|step| step["frame"]["type"] == "agent_start")
        .unwrap();
    for step in &steps[started + 1..] {
        if step["kind"] == "piSteer" {
            let steer = sage
                .journey
                .runtime
                .command(AdapterCommand::Steer {
                    prompt: Prompt::new("prompt", "Synthetic steer.").unwrap(),
                    client_message_id: RequiredText::new("client", "steer").unwrap(),
                })
                .unwrap();
            queue(&replies, &mut sage.journey.runtime, steer);
        }
        sage_test_fixtures::run_pi_step_for_test(step, &mut Child(Rc::clone(&replies)), &mut sage);
    }
    let (cards, tool_errors) = (sage.cards, std::mem::take(&mut sage.tool_errors));
    let events = std::mem::take(&mut sage.events);
    drop(sage);
    assert!(replies.borrow().is_empty(), "{case}: unread Sage reply");
    Outcome {
        journey,
        cards,
        events,
        tool_errors,
    }
}

fn text(outcome: &Outcome, path: &str) -> Option<String> {
    std::fs::read_to_string(outcome.journey.root.join(path)).ok()
}

fn ended(outcome: &Outcome) -> Vec<(bool, &str)> {
    outcome
        .tool_errors
        .iter()
        .map(|(error, text)| (*error, text.as_str()))
        .collect()
}

const WRITTEN: (bool, &str) = (false, "Workspace file updated by Sage.");

#[test]
fn pi_bridge_fixture_cases_drive_the_real_approval_and_write_path() {
    use PermissionDecision::AllowOnce;
    let denied_text = (true, Refusal::Denied.message());
    let created = "src/bridge-note.txt";
    let approved = replay("pi-bridge-write-new", AllowOnce);
    assert_eq!((approved.cards, ended(&approved)), (1, vec![WRITTEN]));
    assert_eq!(
        text(&approved, created).as_deref(),
        Some("Created through the Sage bridge.\n")
    );
    let denied = replay("pi-bridge-write-new", PermissionDecision::DENY);
    assert_eq!((denied.cards, ended(&denied)), (1, vec![denied_text]));
    assert_eq!(text(&denied, created), None);

    let edited = replay("pi-bridge-edit-existing", AllowOnce);
    assert_eq!((edited.cards, ended(&edited)), (1, vec![WRITTEN]));
    assert_eq!(
        text(&edited, "src/example.ts").as_deref(),
        Some("export const example = 2;\n")
    );
    let kept = replay("pi-bridge-edit-existing", PermissionDecision::DENY);
    assert_eq!((kept.cards, ended(&kept)), (1, vec![denied_text]));
    assert_eq!(
        text(&kept, "src/example.ts").as_deref(),
        Some("export const example = 1;\n")
    );

    for case in [
        "pi-bridge-git-config-refused",
        "pi-bridge-device-name-refused",
    ] {
        let refused = replay(case, AllowOnce);
        assert_eq!(
            (refused.cards, ended(&refused)),
            (0, vec![(true, Refusal::ProtectedPath.message())]),
            "{case}"
        );
        assert!(!refused.journey.root.join(".git").exists(), "{case}");
        assert_eq!(bridge_writes(&refused.journey.runtime), 0);
    }

    let replayed = replay("pi-bridge-replay-refused", AllowOnce);
    assert_eq!((replayed.cards, ended(&replayed)), (1, vec![WRITTEN]));
    assert_eq!(
        text(&replayed, "src/bridge-replay.txt").as_deref(),
        Some("First approved write.\n")
    );
    let replayed = replay("pi-bridge-replay-refused", PermissionDecision::DENY);
    assert_eq!((replayed.cards, ended(&replayed)), (1, vec![denied_text]));
    assert_eq!(text(&replayed, "src/bridge-replay.txt"), None);
}

#[cfg(all(windows, debug_assertions))]
#[test]
fn pi_fixture_admits_the_bridge_only_for_cases_that_replay_it() {
    for case in [
        "pi-bridge-write-new",
        "pi-bridge-edit-existing",
        "pi-bridge-git-config-refused",
        "pi-bridge-device-name-refused",
        "pi-bridge-replay-refused",
        "pi-150-full-turn",
    ] {
        assert!(
            sage_acp_protocol::native_cases::native_case_uses_pi_bridge(case),
            "{case}"
        );
    }
    for case in [
        "pi-non-read-denial",
        "pi-turn-completed",
        "pi-bridge-unknown",
    ] {
        assert!(
            !sage_acp_protocol::native_cases::native_case_uses_pi_bridge(case),
            "{case}"
        );
    }
}

#[test]
fn pi_full_turn_fixture_projects_every_surface_and_clears_the_steer_queue() {
    use sage_acp_protocol::{intent::session_event::SessionScopedEvent, lifecycle::TurnState};
    let outcome = replay("pi-150-full-turn", PermissionDecision::AllowOnce);
    assert_eq!(
        (outcome.cards, ended(&outcome)),
        (2, vec![(false, "export const example = 1;"), WRITTEN])
    );
    let asked = outcome.events.iter().find_map(|event| match event {
        AdapterEvent::PermissionRequest {
            payload:
                NormalizedPayload::PermissionRequest {
                    user_input: Some(form),
                    ..
                },
            ..
        } => Some(form),
        _ => None,
    });
    let question = &asked.expect("question card").questions.as_slice()[0];
    assert_eq!(
        (
            question.question.as_str(),
            question.kind,
            question.initial_text.as_ref().map(|text| text.as_str())
        ),
        (
            "Describe the note",
            sage_acp_protocol::intent::user_input::UserInputKind::Multiline,
            Some("A short note")
        )
    );
    assert_eq!(
        text(&outcome, "src/pi-note.txt").as_deref(),
        Some("Created through the Sage bridge on Pi 1.5.\n")
    );
    let events = &outcome.events;
    let item = |wanted: &str| {
        events.iter().any(|event| match event {
            AdapterEvent::Item { payload, .. } => match payload {
                NormalizedPayload::ThoughtSummary { summary } => summary.as_str() == wanted,
                NormalizedPayload::Text { text } => text.as_str() == wanted,
                _ => false,
            },
            _ => false,
        })
    };
    assert!(item("Checking the synthetic example first."));
    assert!(item("Adjusted after your steer."));
    let session = |wanted: &str| {
        events.iter().any(|event| match event {
            AdapterEvent::Session { event, .. } => match event {
                SessionScopedEvent::Notice(notice) => notice.text.as_str() == wanted,
                SessionScopedEvent::Title { title: Some(title) } => title.as_str() == wanted,
                _ => false,
            },
            _ => false,
        })
    };
    assert!(session("Synthetic extension notice."));
    assert!(session("Synthetic Pi session"));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AdapterEvent::SteerResponse { accepted: true, .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        AdapterEvent::Usage {
            payload: NormalizedPayload::Usage {
                input_tokens: 12_400,
                output_tokens: 600,
                context_window: Some(200_000),
            },
            ..
        }
    )));
    assert!(matches!(
        events
            .iter()
            .rfind(|event| matches!(event, AdapterEvent::Turn { .. })),
        Some(AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        })
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AdapterEvent::Unsupported(_) | AdapterEvent::Error(_))),
        "{events:?}"
    );
}
