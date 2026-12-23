use super::{
    TurnUndo,
    route::{FILES_STAY, Rewind},
};
use crate::{
    service::{
        AcpService,
        file_rewind::{RESTORED_NOT_CUT, RESTORED_RECOVERING},
    },
    test_support::rewind_history as history,
    transcript_quote::Prompt,
};
use sage_acp_core::{NativeRpcReply, SessionControlError};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageRootId, SageTurnId},
    intent::{ExternalId, SafeResourceRef},
    scheduler::RuntimeOwner,
    session_control::SessionControl,
};
use sage_acp_store::{AdapterStoreOwner, TurnUndoneCommand, record_agent_write};
use sha2::Digest;
use std::{path::PathBuf, sync::Mutex};

const AGENT: &str = "fn agent() {}\n";
const SECOND: &str = "fn second() {}\n";
const THIRD: &str = "fn third() {}\n";
const BEFORE: &str = "fn before() {}\n";
const PREVIEWS: &str = "2.1.326";

struct Written {
    history: history::History,
    service: AcpService,
    owner: RuntimeOwner,
    turn: SageTurnId,
    file: PathBuf,
    locked: PathBuf,
    planned: Vec<PathBuf>,
    undo: TurnUndo,
    before: &'static str,
}

fn wrote(history: &history::History, owner: &RuntimeOwner, name: &str, text: &str) {
    let fixture = &history.fixture;
    let root = sage_workbench_store::ProjectRegistryStore::root_records(
        &fixture.database,
        fixture.project.as_str(),
    )
    .unwrap()
    .remove(0);
    let mut connection = fixture.database.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    record_agent_write(
        &transaction,
        &AdapterStoreOwner {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            turn_id: history.turns.last().unwrap().clone(),
            binding_digest: "c2".repeat(32),
            external_session_id: ExternalId::new("externalSessionId", "thread-a").unwrap(),
        },
        &SafeResourceRef::new(SageRootId::parse(&root.id).unwrap(), name).unwrap(),
        Some(&sha2::Sha256::digest(text.as_bytes()).into()),
        1,
    )
    .unwrap();
    transaction.commit().unwrap();
}

fn written(on_disk: &str, claude: &str, legacy: bool) -> Written {
    use crate::test_support::turn_undo_fixture::{CAPABILITIES, Fixture};
    let rewind = sage_binding_claude::sdk::rewind_capability(claude);
    let mut capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1 =
        serde_json::from_str(CAPABILITIES).unwrap();
    capabilities.rewind = rewind;
    let fixture = Fixture::with_thread(
        sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID,
        "thread-a",
        &serde_json::to_string(&capabilities).unwrap(),
    );
    let service = AcpService::new(fixture.database.clone()).unwrap();
    fixture.run();
    let mut history = history::History {
        fixture,
        turns: Vec::new(),
    };
    let prompt = Prompt::new("prompt", "edit a.rs").unwrap();
    if legacy {
        history.historical_turn(prompt, None);
    } else {
        history.turn(prompt, None);
    }
    let fixture = &history.fixture;
    let turn = history.turns[0].clone();
    let owner = RuntimeOwner {
        project_id: fixture.project.clone(),
        chat_id: fixture.chat.clone(),
        session_id: SageAgentSessionId::parse("session-a").unwrap(),
        runtime_epoch: RuntimeEpoch::new(fixture.epoch() as u64).unwrap(),
    };
    let root = sage_workbench_store::ProjectRegistryStore::root_records(
        &fixture.database,
        fixture.project.as_str(),
    )
    .unwrap()
    .remove(0);
    let file = root.absolute_path.join("a.rs");
    let locked = root.absolute_path.join("b.rs");
    std::fs::write(&file, on_disk).unwrap();
    std::fs::write(&locked, AGENT).unwrap();
    for name in ["a.rs", "b.rs"] {
        wrote(&history, &owner, name, AGENT);
    }
    Written {
        history,
        service,
        owner,
        turn,
        planned: vec![file.clone()],
        file,
        locked,
        undo: TurnUndo::from_capability(rewind).unwrap(),
        before: BEFORE,
    }
}

type Outcome = Result<(TurnUndoneCommand, Option<SafeText<512>>, bool), SessionControlError>;

impl Written {
    fn rewind(
        &self,
        mode: Rewind,
        cut: fn() -> Result<NativeRpcReply, SessionControlError>,
    ) -> (Outcome, Vec<&'static str>) {
        let steps = Mutex::new(Vec::new());
        let (file, turn) = (&self.file, &self.turn);
        let mut control = |control: SessionControl| {
            let (step, reply) = match control {
                SessionControl::RewindFiles { dry_run: true, .. } => (
                    "dry run",
                    Ok(NativeRpcReply::FileRewindPlan(
                        self.planned
                            .iter()
                            .filter(|path| std::fs::read_to_string(path).unwrap() != self.before)
                            .cloned()
                            .collect(),
                    )),
                ),
                SessionControl::RewindFiles { .. } => {
                    std::fs::write(file, self.before).unwrap();
                    ("restore", Ok(NativeRpcReply::Controlled(None)))
                }
                SessionControl::RewindConversation { before } => {
                    assert_eq!(&before.turn_id, turn);
                    ("cut", cut())
                }
                SessionControl::UndoTurn { turn_id } => {
                    assert_eq!(&turn_id, turn);
                    ("undo", Ok(NativeRpcReply::Controlled(None)))
                }
                _ => panic!("only undo, file and conversation rewinds"),
            };
            steps.lock().unwrap().push(step);
            reply
        };
        let outcome = crate::test_support::block_on(self.service.rewind_turn(
            &self.owner,
            &self.turn,
            self.undo,
            mode,
            &mut control,
            || Ok::<_, String>(self.cut_at()),
        ));
        (outcome, steps.into_inner().unwrap())
    }

    fn cut_at(&self) -> Option<String> {
        (self.history.turns[0] != self.turn).then(|| "00000000-0000-4000-8000-000000000002".into())
    }

    fn edits_again(&mut self, text: &str) {
        self.history
            .turn(Prompt::new("prompt", "edit a.rs again").unwrap(), None);
        std::fs::write(&self.file, text).unwrap();
        wrote(&self.history, &self.owner, "a.rs", text);
    }

    fn undo_edit(&mut self, index: usize, before: &'static str) -> Outcome {
        self.turn = self.history.turns[index].clone();
        self.before = before;
        let outcome = self.rewind(UNDO, CUT).0;
        if let Ok((command, ..)) = &outcome {
            sage_acp_store::record_turn_undone(&self.history.fixture.database, command).unwrap();
        }
        outcome
    }

    fn untouched(&self) {
        let fixture = &self.history.fixture;
        sage_acp_store::ensure_turn_undo_settled(
            &fixture.database,
            fixture.project.as_str(),
            fixture.chat.as_str(),
        )
        .unwrap();
        assert_eq!(fixture.page_turns(), [self.turn.as_str()]);
    }

    fn cut(&self, command: &TurnUndoneCommand) {
        let fixture = &self.history.fixture;
        sage_acp_store::record_turn_undone(&fixture.database, command).unwrap();
        assert!(fixture.page_turns().is_empty());
    }

    fn on_disk(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }
}

const UNDO: Rewind = Rewind::Undo { keep_files: false };
const CUT: fn() -> Result<NativeRpcReply, SessionControlError> =
    || Ok(NativeRpcReply::Controlled(None));

#[test]
fn undo_refuses_a_file_changed_since_the_agent_wrote_it_and_leaves_it_untouched() {
    let written = written("fn user() {}\n", PREVIEWS, false);
    let (outcome, steps) = written.rewind(UNDO, CUT);
    assert!(matches!(
        outcome,
        Err(SessionControlError::Refused(Some(text)))
            if text.as_str().starts_with("1 of the files changed since the agent wrote them")
    ));
    assert_eq!(steps, ["dry run"]);
    assert_eq!(written.on_disk(), "fn user() {}\n");
    written.untouched();
    let (outcome, steps) = written.rewind(Rewind::Undo { keep_files: true }, CUT);
    let (command, summary, restored) = outcome.unwrap();
    assert!(steps.is_empty() && !restored);
    assert_eq!(summary.unwrap().as_str(), FILES_STAY);
    assert_eq!(written.on_disk(), "fn user() {}\n");
    written.cut(&command);
}

#[test]
fn undo_with_clean_files_restores_them_then_cuts_the_turn() {
    let written = written(AGENT, PREVIEWS, false);
    let (outcome, steps) = written.rewind(UNDO, CUT);
    let (command, summary, restored) = outcome.unwrap();
    assert_eq!(steps, ["dry run", "restore", "dry run", "cut"]);
    assert!(restored);
    assert_eq!(summary.unwrap().as_str(), "Restored 1 file");
    written.cut(&command);
}

#[test]
fn undo_names_the_files_that_could_not_be_restored() {
    let mut written = written(AGENT, PREVIEWS, false);
    written.planned.push(written.locked.clone());
    let (outcome, _) = written.rewind(UNDO, CUT);
    let (command, summary, restored) = outcome.unwrap();
    assert!(restored);
    assert_eq!(summary.unwrap().as_str(), "Restored 1 of 2 files");
    written.cut(&command);
}

#[test]
fn undo_of_a_turn_the_seam_cannot_check_cuts_the_conversation_and_keeps_files() {
    let written = written(AGENT, PREVIEWS, true);
    let (outcome, steps) = written.rewind(UNDO, CUT);
    let (command, summary, restored) = outcome.unwrap();
    assert!(steps.is_empty() && !restored);
    assert_eq!(summary.unwrap().as_str(), FILES_STAY);
    assert_eq!(written.on_disk(), AGENT);
    written.cut(&command);
}

#[test]
fn undo_without_a_file_preview_keeps_the_bindings_own_undo() {
    let written = written(AGENT, "2.1.300", false);
    let (outcome, steps) = written.rewind(UNDO, CUT);
    let (command, _, restored) = outcome.unwrap();
    assert_eq!(steps, ["undo"]);
    assert!(!restored);
    written.cut(&command);
}

#[test]
fn a_cut_failing_after_files_are_restored_says_the_files_were_restored() {
    let written = written(AGENT, PREVIEWS, false);
    let (outcome, steps) = written.rewind(Rewind::Conversation { files: true }, || {
        Err(SessionControlError::Refused(None))
    });
    assert!(matches!(
        outcome,
        Err(SessionControlError::Refused(Some(text))) if text.as_str() == RESTORED_NOT_CUT
    ));
    assert_eq!(steps, ["dry run", "restore", "dry run", "cut"]);
    written.untouched();
    std::fs::write(&written.file, AGENT).unwrap();
    let (outcome, steps) = written.rewind(Rewind::Conversation { files: true }, || {
        Ok(NativeRpcReply::Rejected)
    });
    assert!(matches!(
        outcome,
        Err(SessionControlError::RecoveryRequired(Some(text)))
            if text.as_str() == RESTORED_RECOVERING
    ));
    assert_eq!(steps, ["dry run", "restore", "dry run", "cut"]);
}

fn edited_three_times() -> Written {
    let mut written = written(AGENT, PREVIEWS, false);
    written.edits_again(SECOND);
    written.edits_again(THIRD);
    written
}

#[test]
fn undoing_turn_after_turn_restores_the_file_they_all_edited() {
    let mut written = edited_three_times();
    for (index, before) in [(2, SECOND), (1, AGENT), (0, BEFORE)] {
        let (_, summary, restored) = written.undo_edit(index, before).unwrap();
        assert!(restored);
        assert_eq!(summary.unwrap().as_str(), "Restored 1 file");
        assert_eq!(written.on_disk(), before);
    }
}

#[test]
fn a_second_undo_keeps_a_file_edited_by_hand_after_the_first() {
    let mut written = edited_three_times();
    written.undo_edit(2, SECOND).unwrap();
    std::fs::write(&written.file, "fn user() {}\n").unwrap();
    assert!(matches!(
        written.undo_edit(1, AGENT),
        Err(SessionControlError::Refused(Some(text)))
            if text.as_str().starts_with("1 of the files changed since the agent wrote them")
    ));
    assert_eq!(written.on_disk(), "fn user() {}\n");
}
