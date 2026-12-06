use std::path::Path;

use serde_json::Value;

use super::{
    bridge::{BridgeCommand, BridgeEvent, SdkBridge, TurnOutcome},
    launch::SessionLaunch,
    tools::ToolSpec,
};
use sage_acp_core::{
    goal::NativeRpcReply,
    prompt::{Mention, Mentions, Prompt},
};
use sage_acp_protocol::{
    intent::{
        NormalizedPlanEntry, NormalizedPlanState, ToolCategory, session_event::SessionScopedEvent,
    },
    permissions::PermissionDecision,
};

const SESSION: &str = "0b7d6c8e-3c1a-4f7e-9a51-2f6d8c1e4b90";

struct Replay {
    events: Vec<BridgeEvent>,
    steers: Vec<(String, bool)>,
    notices: Vec<String>,
    activities: Vec<(String, String, String)>,
    forked: Option<String>,
}

struct Launched<'a> {
    launch: &'a SessionLaunch,
    config: &'a Path,
    cwd: &'a Path,
    fork: bool,
}

struct Profile(std::path::PathBuf);

impl Profile {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("sage-sdk-replay-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        Self(root)
    }

    fn config(&self) -> std::path::PathBuf {
        self.0.join("config")
    }

    fn cwd(&self) -> std::path::PathBuf {
        self.0.join("project")
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn replay_with(case: &str, prompts: &[Prompt]) -> Replay {
    let profile = Profile::new();
    let launch = SessionLaunch {
        session_id: SESSION.into(),
        resume: false,
        model: None,
        rewind_at: None,
    };
    let (config, cwd) = (profile.config(), profile.cwd());
    let launched = Launched {
        launch: &launch,
        config: &config,
        cwd: &cwd,
        fork: false,
    };
    replay_in(case, prompts, &launched)
}

fn replay_in(case: &str, prompts: &[Prompt], launched: &Launched) -> Replay {
    let session = launched.launch.session_id.as_str();
    let mut bridge = SdkBridge::new(session.into(), None);
    let mut events = Vec::new();
    let mut steers = Vec::new();
    let mut notices = Vec::new();
    let mut activities = Vec::new();
    let mut forked = None;
    let mut prompts = prompts.iter().zip(3..);
    let client = |kind: Option<&str>, frames: Vec<Value>| {
        let mut sent = Vec::new();
        for frame in frames {
            let inbound = bridge.inbound(&frame).expect("SDK frame maps");
            sent.extend(inbound.replies);
            steers.extend(inbound.steers);
            for event in inbound.session {
                match event {
                    SessionScopedEvent::Notice(notice) => {
                        notices.push(notice.text.as_str().to_owned());
                    }
                    SessionScopedEvent::Activity(activity) => {
                        activities.push((
                            activity.kind.as_str().to_owned(),
                            activity.label.as_str().to_owned(),
                            activity
                                .progress
                                .map_or_else(String::new, |p| p.as_str().to_owned()),
                        ));
                    }
                    _ => {}
                }
            }
            if let Some(NativeRpcReply::Forked(id)) = inbound.native {
                forked = Some(id.as_str().to_owned());
            }
            events.extend(inbound.events);
        }
        let command = match kind {
            Some("claudeSdkInitialize") => BridgeCommand::Initialize,
            Some("claudeSdkSettings") => BridgeCommand::StartSession,
            Some("claudeSdkPrompt") => {
                let (prompt, id) = prompts.next().expect("a prompt to send");
                BridgeCommand::Prompt {
                    client_request_id: id.to_string(),
                    prompt,
                    capabilities: None,
                    message_id: None,
                }
            }
            Some("claudeSdkFollowUp") => {
                sent.push(bridge.steer("Only the first page").expect("steer").0);
                return sent;
            }
            Some("claudeSdkInterrupt") => BridgeCommand::Cancel,
            Some("claudeSdkPermission") => {
                let asked = events
                    .iter()
                    .rev()
                    .find_map(|event| match event {
                        BridgeEvent::PermissionAsk(ask) => Some(ask.wire_id.clone()),
                        _ => None,
                    })
                    .expect("permission asked");
                sent.push(
                    bridge
                        .outbound(BridgeCommand::ResolvePermission {
                            wire_id: &asked,
                            decision: &PermissionDecision::AllowOnce,
                        })
                        .expect("permission reply maps"),
                );
                return sent;
            }
            Some("claudeSdkIdle") if launched.fork => {
                sent.push(
                    bridge
                        .fork(Some(launched.config.to_path_buf()))
                        .expect("fork"),
                );
                return sent;
            }
            _ => return sent,
        };
        sent.push(bridge.outbound(command).expect("SDK request maps"));
        sent
    };
    sage_test_fixtures::claude_sdk_wire_for_test(
        case,
        &launched.launch.session_args(Some(launched.config)).unwrap(),
        launched.config,
        launched.cwd,
        client,
    );
    Replay {
        events,
        steers,
        notices,
        activities,
        forked,
    }
}

fn replay(case: &str) -> Vec<BridgeEvent> {
    replay_with(case, &[text("Inspect")]).events
}

fn text(text: &str) -> Prompt {
    Prompt::new("prompt", text).unwrap()
}

fn said(events: &[BridgeEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            BridgeEvent::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn prompt_outcome(events: &[BridgeEvent], id: u64) -> &TurnOutcome {
    let target = id.to_string();
    events
        .iter()
        .find_map(|event| match event {
            BridgeEvent::TurnEnd {
                client_request_id,
                outcome,
            } if *client_request_id == target => Some(outcome),
            _ => None,
        })
        .expect("prompt settles")
}

fn prompt_reply(events: &[BridgeEvent]) -> &TurnOutcome {
    prompt_outcome(events, 3)
}

#[test]
fn a_completed_turn_streams_thinking_and_text_once() {
    let events = replay("claude-sdk-turn-completed");
    let thoughts = events
        .iter()
        .filter(|e| matches!(e, BridgeEvent::Thought { .. }))
        .count();
    let texts = events
        .iter()
        .filter(|e| matches!(e, BridgeEvent::Text { .. }))
        .count();
    let size = events.iter().find_map(|e| match e {
        BridgeEvent::Usage { size: Some(s), .. } => Some(*s),
        _ => None,
    });
    assert_eq!(thoughts, 1);
    assert_eq!(texts, 1);
    assert_eq!(size, Some(200_000));
    assert_eq!(prompt_reply(&events), &TurnOutcome::Completed);
}

#[test]
fn an_edit_renders_its_diff_and_completes() {
    let events = replay("claude-sdk-file-edit");
    let starts: Vec<ToolSpec> = events
        .iter()
        .filter_map(|e| match e {
            BridgeEvent::ToolStart { name, input, .. } => Some(ToolSpec::from_call(name, input)),
            _ => None,
        })
        .collect();
    let categories: Vec<_> = starts.iter().map(|s| s.category).collect();
    assert_eq!(categories, [ToolCategory::Read, ToolCategory::Edit]);
    let diff = &starts[1].diffs[0];
    assert!(diff.path.ends_with("example.ts"));
    assert_eq!(diff.new_text, "export const example = 2;");
    let finishes: Vec<bool> = events
        .iter()
        .filter_map(|e| match e {
            BridgeEvent::ToolFinish { failed, .. } => Some(*failed),
            _ => None,
        })
        .collect();
    assert!(!finishes.is_empty() && finishes.iter().all(|f| !*f));
}

#[test]
fn an_approved_tool_runs_after_the_permission_round_trip() {
    let events = replay("claude-sdk-tool-approval");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BridgeEvent::PermissionAsk(_)))
    );
    let label = events
        .iter()
        .find_map(|e| match e {
            BridgeEvent::ToolStart { name, input, .. } => {
                Some(ToolSpec::from_call(name, input).label)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(label, "git status --short");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BridgeEvent::ToolFinish { failed: false, .. }))
    );
    assert_eq!(prompt_reply(&events), &TurnOutcome::Completed);
}

#[test]
fn todos_become_the_plan_without_a_tool_row() {
    let events = replay("claude-sdk-plan");
    let plan: Vec<&NormalizedPlanEntry> = events
        .iter()
        .find_map(|e| match e {
            BridgeEvent::Plan(entries) => Some(entries.iter().collect()),
            _ => None,
        })
        .unwrap();
    assert_eq!(plan[1].label.as_str(), "Updating the synthetic example");
    assert_eq!(plan[1].state, NormalizedPlanState::InProgress);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, BridgeEvent::ToolStart { .. }))
    );
}

#[test]
fn stopped_failed_and_signed_out_turns_end_as_the_other_harnesses_do() {
    let stopped = replay("claude-sdk-turn-stopped");
    assert_eq!(prompt_reply(&stopped), &TurnOutcome::Cancelled);
    let failed = replay("claude-sdk-turn-error");
    assert!(
        matches!(prompt_reply(&failed), TurnOutcome::Failed { detail } if detail.contains("Overloaded")),
        "{failed:?}"
    );
    let signed_out = replay("claude-sdk-sign-in");
    assert!(
        matches!(prompt_reply(&signed_out), TurnOutcome::AuthRequired { .. }),
        "{signed_out:?}"
    );
}

#[test]
fn a_message_sent_during_a_tool_runs_in_the_same_turn() {
    let Replay { events, steers, .. } =
        replay_with("claude-sdk-follow-up-tool", &[text("Inspect")]);
    assert!(
        matches!(&steers[..], [(_, true), ..]),
        "queued and accepted"
    );
    assert!(
        said(&events).contains("Only the first page"),
        "Claude answers it"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BridgeEvent::ToolFinish { failed: false, .. }))
    );
    assert_eq!(prompt_reply(&events), &TurnOutcome::Completed);
}

#[test]
fn a_message_sent_during_a_reply_runs_after_it_before_the_turn_ends() {
    let Replay { events, steers, .. } =
        replay_with("claude-sdk-follow-up-reply", &[text("Inspect")]);
    assert!(matches!(&steers[..], [(_, true), ..]));
    let said = said(&events);
    let reply = said.find("still being read.").expect("the reply streams");
    let answer = said
        .find("Only the first page")
        .expect("then the message runs");
    assert!(reply < answer);
    let ends = events
        .iter()
        .filter(|e| matches!(e, BridgeEvent::TurnEnd { client_request_id, .. } if client_request_id == "3"))
        .count();
    assert_eq!(ends, 1, "one turn, ended once");
    assert_eq!(prompt_reply(&events), &TurnOutcome::Completed);
}

#[test]
fn stop_withdraws_a_waiting_message_and_cancels_the_turn() {
    let Replay { events, steers, .. } =
        replay_with("claude-sdk-follow-up-stop", &[text("Inspect")]);
    let uuid = &steers[0].0;
    assert_eq!(steers, [(uuid.clone(), true), (uuid.clone(), false)]);
    assert!(
        !said(&events).contains("Only the first page"),
        "it never ran"
    );
    assert_eq!(prompt_reply(&events), &TurnOutcome::Cancelled);
}

#[test]
fn compact_after_an_answer_ends_its_own_turn_and_keeps_the_summary_private() {
    let Replay {
        events,
        notices,
        activities,
        ..
    } = replay_with("claude-sdk-compact", &[text("Inspect"), text("/compact")]);
    assert_eq!(prompt_outcome(&events, 3), &TurnOutcome::Completed);
    assert_eq!(prompt_outcome(&events, 4), &TurnOutcome::Completed);
    assert!(
        notices.is_empty(),
        "compaction must not spam notice banners: {notices:?}"
    );
    assert!(
        activities
            .iter()
            .any(|(kind, label, _)| kind == "compaction" && label == "Context compacted"),
        "expected compaction timeline activity, got {activities:?}"
    );
    let activity_text: String = activities
        .iter()
        .flat_map(|(_, l, p)| [l.as_str(), p.as_str()])
        .collect();
    let shown = said(&events) + &notices.concat() + &activity_text;
    assert!(!shown.contains("the synthetic example was reviewed"));
}

#[test]
fn compact_in_a_new_chat_says_there_is_nothing_to_compact() {
    let events = replay_with("claude-sdk-compact-empty", &[text("/compact")]).events;
    assert_eq!(said(&events), "Error: No messages to compact");
    assert_eq!(prompt_reply(&events), &TurnOutcome::Completed);
}

#[test]
fn each_prompt_is_echoed_as_claude_code_received_it() {
    let profile = Profile::new();
    let (config, cwd) = (profile.config(), profile.cwd());
    std::fs::write(cwd.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(cwd.join("large.log"), "big log\n").unwrap();
    let link = |name: &str| {
        let mut p = Prompt::new("prompt", "Read this").unwrap();
        let mention = Mention {
            uri: url::Url::from_file_path(cwd.join(name))
                .unwrap()
                .to_string(),
            name: name.into(),
            size: 8,
            text: None,
        };
        p.mentions = Mentions(Some([mention].into()));
        p
    };
    let launch = SessionLaunch {
        session_id: SESSION.into(),
        resume: false,
        model: None,
        rewind_at: None,
    };
    let launched = Launched {
        launch: &launch,
        config: &config,
        cwd: &cwd,
        fork: false,
    };
    let events = replay_in(
        "claude-sdk-prompt-echo",
        &[link(".env"), link("large.log")],
        &launched,
    )
    .events;
    let said = said(&events);
    let (first, second) = said.split_at(said.rfind("Synthetic replay received").unwrap());
    assert!(first.contains("(Not attached: Sage does not send credential files.)"));
    let large = cwd.join("large.log");
    assert!(
        second.contains(&format!("@{}", large.display())),
        "{second}"
    );
    assert_eq!(prompt_outcome(&events, 4), &TurnOutcome::Completed);
}

#[test]
fn a_fork_chat_carries_the_first_chats_turn_from_its_saved_transcript() {
    let profile = Profile::new();
    let (config, cwd) = (profile.config(), profile.cwd());
    let chat = |launch: &SessionLaunch, prompt_text: &str, fork: bool| {
        let launched = Launched {
            launch,
            config: &config,
            cwd: &cwd,
            fork,
        };
        replay_in("claude-sdk-fork", &[text(prompt_text)], &launched)
    };
    let source = SessionLaunch {
        session_id: SESSION.into(),
        resume: false,
        model: None,
        rewind_at: None,
    };
    let first = chat(&source, "Remember the synthetic example", true);
    assert!(said(&first.events).contains(&format!("Claude Code session {SESSION}, new.")));
    let fork = SessionLaunch {
        session_id: first.forked.expect("the chat forks"),
        resume: true,
        model: None,
        rewind_at: None,
    };
    let flags = fork.session_args(Some(&config)).unwrap();
    assert_eq!(
        flags[..2],
        ["--resume", SESSION],
        "the fork starts from its source"
    );
    assert!(flags.iter().any(|flag| flag == "--fork-session"));

    let forked = said(&chat(&fork, "What did I ask first?", false).events);
    assert!(
        forked.contains(&format!("forked from {SESSION} through message")),
        "{forked}"
    );
    assert!(forked.contains("with 2 entries"), "{forked}");
    assert!(
        forked.contains("User: Remember the synthetic example"),
        "{forked}"
    );
    let copy = super::fork::claude_session(&fork.session_id).to_owned();
    assert_eq!(
        fork.session_args(Some(&config)).unwrap(),
        ["--resume", copy.as_str()]
    );
    let resumed = said(&chat(&fork, "And now?", false).events);
    assert!(resumed.contains(&format!(
        "Claude Code session {copy}, resumed with 4 entries."
    )));
    assert!(resumed.contains("User: What did I ask first?"), "{resumed}");
}
