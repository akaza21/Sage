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
const SECOND: &str = "fn agent() {}\nfn second() {}\n";
const THIRD: &str = "fn agent() {}\nfn third() {}\n";
const PERSON: &str = "fn agent() {}\nfn person() {}\n";
const BEFORE: &str = "fn before() {}\n";
const PREVIEWS: &str = "2.1.326";

struct Written {
    history: history::History,
    service: AcpService,
    owner: RuntimeOwner,
    turn: SageTurnId,
    root: SageRootId,
    file: PathBuf,
    locked: PathBuf,
    planned: Vec<PathBuf>,
    undo: TurnUndo,
    before: String,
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
    let mut connection = fixture.database.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    for name in ["a.rs", "b.rs"] {
        record_agent_write(
            &transaction,
            &AdapterStoreOwner {
                project_id: owner.project_id.clone(),
                chat_id: owner.chat_id.clone(),
                session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                turn_id: turn.clone(),
                binding_digest: "c2".repeat(32),
                external_session_id: ExternalId::new("externalSessionId", "thread-a").unwrap(),
            },
            &SafeResourceRef::new(SageRootId::parse(&root.id).unwrap(), name).unwrap(),
            Some(&sha2::Sha256::digest(AGENT.as_bytes()).into()),
            1,
        )
        .unwrap();
    }
    transaction.commit().unwrap();
    drop(connection);
    Written {
        history,
        service,
        owner,
        turn,
        root: SageRootId::parse(&root.id).unwrap(),
        planned: vec![file.clone()],
        file,
        locked,
        undo: TurnUndo::from_capability(rewind).unwrap(),
        before: BEFORE.into(),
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
                    std::fs::write(file, &self.before).unwrap();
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
        let cut_at = (self.history.turns[0] != self.turn)
            .then(|| "00000000-0000-4000-8000-000000000002".to_owned());
        let outcome = crate::test_support::block_on(self.service.rewind_turn(
            &self.owner,
            &self.turn,
            self.undo,
            mode,
            &mut control,
            || Ok::<_, String>(cut_at),
        ));
        (outcome, steps.into_inner().unwrap())
    }

    fn edited_in_turns(turns: &[&[(&str, &str)]]) -> Self {
        let turns: Vec<_> = turns
            .iter()
            .map(|edits| (*edits, edits.last().unwrap().1))
            .collect();
        Self::left_by_turns(&turns)
    }

    fn left_by_turns(turns: &[(&[(&str, &str)], &str)]) -> Self {
        let mut written = written(AGENT, PREVIEWS, false);
        let root = sage_workbench_store::ProjectRegistryStore::root_records(
            &written.history.fixture.database,
            written.owner.project_id.as_str(),
        )
        .unwrap()
        .remove(0);
        written.file = root.absolute_path.join("c.rs");
        written.planned = vec![written.file.clone()];
        let file = SafeResourceRef::new(written.root.clone(), "c.rs").unwrap();
        for (edits, left) in turns {
            written.history.turn_editing(&file, edits, left);
            std::fs::write(&written.file, left).unwrap();
        }
        written
    }

    fn undo_from(&mut self, turn: usize, before: &str, mode: Rewind) -> Outcome {
        self.turn = self.history.turns[turn].clone();
        self.before = before.to_owned();
        let outcome = self.rewind(mode, CUT).0;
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
            if text.as_str().starts_with("“a.rs” changed since the agent's last edit")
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

fn assert_refused(outcome: &Outcome, reason: &str) {
    assert!(
        matches!(
            outcome,
            Err(SessionControlError::Refused(Some(text))) if text.as_str().starts_with(reason)
        ),
        "{outcome:?}"
    );
}

fn assert_refused_as_changed(outcome: &Outcome) {
    assert_refused(outcome, "“c.rs” changed since the agent's last edit");
}

fn assert_unverified(outcome: &Outcome) {
    assert_refused(outcome, "Sage can't verify “c.rs”");
}

const FROM_HERE: Rewind = Rewind::Conversation { files: true };

#[test]
fn undoing_turn_after_turn_restores_the_file_they_all_edited() {
    let mut written = Written::edited_in_turns(&[
        &[(BEFORE, SECOND), (SECOND, AGENT)],
        &[(AGENT, SECOND)],
        &[(SECOND, THIRD)],
    ]);
    for (turn, before) in [(3, SECOND), (2, AGENT), (1, BEFORE)] {
        let (_, summary, restored) = written.undo_from(turn, before, UNDO).unwrap();
        assert!(restored);
        assert_eq!(summary.unwrap().as_str(), "Restored 1 file");
        assert_eq!(written.on_disk(), before);
    }
}

#[test]
fn undoing_several_turns_at_once_restores_the_file_they_all_edited() {
    let mut written =
        Written::edited_in_turns(&[&[(BEFORE, AGENT)], &[(AGENT, SECOND)], &[(SECOND, THIRD)]]);
    written.undo_from(1, BEFORE, FROM_HERE).unwrap();
    assert_eq!(written.on_disk(), BEFORE);
}

#[test]
fn a_file_with_windows_line_ends_is_restored_turn_after_turn() {
    let windows = |text: &str| text.replace('\n', "\r\n");
    let mut written = Written::edited_in_turns(&[&[(BEFORE, AGENT)], &[(AGENT, SECOND)]]);
    written.undo_from(2, &windows(AGENT), UNDO).unwrap();
    written.undo_from(1, &windows(BEFORE), UNDO).unwrap();
    assert_eq!(written.on_disk(), windows(BEFORE));
}

#[test]
fn an_edit_by_hand_between_two_turns_survives_undoing_one_after_the_other() {
    let mut written = Written::edited_in_turns(&[&[(BEFORE, AGENT)], &[(PERSON, THIRD)]]);
    written.undo_from(2, PERSON, UNDO).unwrap();
    assert_refused_as_changed(&written.undo_from(1, BEFORE, UNDO));
    assert_eq!(written.on_disk(), PERSON);
}

#[test]
fn an_edit_by_hand_between_two_turns_refuses_undoing_both_at_once() {
    let mut written = Written::edited_in_turns(&[&[(BEFORE, AGENT)], &[(PERSON, THIRD)]]);
    assert_refused_as_changed(&written.undo_from(1, BEFORE, FROM_HERE));
    assert_eq!(written.on_disk(), THIRD);
}

#[test]
fn a_command_that_changed_the_file_between_two_edits_refuses_undoing_both_at_once() {
    let mut written = Written::edited_in_turns(&[&[(BEFORE, AGENT)]]);
    let file = SafeResourceRef::new(written.root.clone(), "c.rs").unwrap();
    let history = &mut written.history;
    history.turn_with_command(&file, (AGENT, SECOND));
    history.turn_editing(&file, &[(SECOND, THIRD)], THIRD);
    std::fs::write(&written.file, THIRD).unwrap();
    assert_refused_as_changed(&written.undo_from(1, BEFORE, FROM_HERE));
    assert_eq!(written.on_disk(), THIRD);
}

#[test]
fn an_edit_by_hand_after_an_undo_refuses_the_next_one() {
    let mut written = Written::edited_in_turns(&[&[(BEFORE, AGENT)], &[(AGENT, SECOND)]]);
    written.undo_from(2, AGENT, UNDO).unwrap();
    std::fs::write(&written.file, PERSON).unwrap();
    assert_refused_as_changed(&written.undo_from(1, BEFORE, UNDO));
    assert_eq!(written.on_disk(), PERSON);
}

#[test]
fn a_large_file_stored_as_passages_refuses_undoing_several_turns_at_once() {
    let large = "fn filler() {}\n".repeat(20_000);
    let first = format!("{large}{AGENT}");
    let second = format!("{PERSON}{large}{SECOND}");
    let mut written =
        Written::left_by_turns(&[(&[(BEFORE, AGENT)], &first), (&[(AGENT, SECOND)], &second)]);
    assert_unverified(&written.undo_from(1, BEFORE, FROM_HERE));
    assert_eq!(written.on_disk(), second);
}

#[test]
fn a_large_file_the_agent_then_made_small_refuses_undoing_several_turns_at_once() {
    for rewritten_from in ["", PERSON] {
        let mut written = Written::left_by_turns(&[
            (&[(BEFORE, AGENT)], AGENT),
            (&[(AGENT, SECOND), (rewritten_from, THIRD)], THIRD),
        ]);
        assert_unverified(&written.undo_from(1, BEFORE, FROM_HERE));
        assert_eq!(written.on_disk(), THIRD);
    }
}

#[test]
fn a_failed_edit_recorded_by_an_older_sage_does_not_pass_as_the_agents_write() {
    let mut written = Written::left_by_turns(&[(&[(BEFORE, AGENT)], AGENT), (&[], PERSON)]);
    assert_unverified(&written.undo_from(1, BEFORE, FROM_HERE));
    assert_eq!(written.on_disk(), PERSON);
}
