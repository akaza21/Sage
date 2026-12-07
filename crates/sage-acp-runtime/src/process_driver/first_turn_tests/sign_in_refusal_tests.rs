use super::*;
use crate::JournalLane;
use sage_acp_core::{adapter::RefusalDetail, terminal_detail};
use sage_acp_protocol::lifecycle::TurnTerminalReason;
use sage_acp_store::{projection::TurnTerminalReasonProjection, store::RecoverRuntimeCommand};

const NOTICE: &str = "Claude Code is signed out";
const REMEDIATION: &str = "Run claude auth login, then send again";

fn signed_out_adapter() -> sage_acp_core::test_support::ScriptedAdapter {
    sage_acp_core::test_support::ScriptedAdapter::new()
        .with_refusal_detail(RefusalDetail::new(Some(NOTICE), Some(REMEDIATION)))
        .on_command(move |next_request, command| {
            if matches!(command, AdapterCommand::Prompt { .. }) {
                return Err(AdapterRuntimeError::SignInRequired);
            }
            *next_request += 1;
            Ok(AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                EgressToken::request(*next_request),
            ))
        })
}

fn terminal_reason(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    turn_id: &sage_acp_protocol::contract::SageTurnId,
) -> (TurnState, Option<TurnTerminalReasonProjection>) {
    let page = sage_acp_store::store::load_chat_page(
        &database.connection(),
        project_id.clone(),
        chat_id.clone(),
        None,
    )
    .unwrap();
    let turn = page
        .turns
        .as_slice()
        .iter()
        .find(|turn| &turn.id == turn_id)
        .expect("refused turn");
    (turn.state, turn.terminal_reason.clone())
}

#[test]
fn a_prompt_refused_for_sign_in_before_its_write_fails_as_auth_required_through_release() {
    sage_test_support::test_wait::guarded("sign-in refusal before write", async {
        let fixture = prepare_first_turn_fixture().await;
        let (live, completed) = fixture.into_completed(
            signed_out_adapter(),
            Transport(Mutex::new(VecDeque::new())),
            default_no_control(),
        );
        let (mailbox, context) = live.idle_worker_context();
        let state = FirstTurnWorkerState::Idle(Box::new(completed));
        let (state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            live.prepare_prompt_cmd(ClientIntentId::new(), "hello", 3),
        )
        .await;
        let Ok(WorkerReply::Prepared(turn_id)) = reply else {
            panic!("prepared turn")
        };
        let (state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            WorkerCommand::DispatchPrompt {
                owner: live.owner.clone(),
                turn_id: turn_id.clone(),
            },
        )
        .await;
        assert!(matches!(reply, Err(HostError::SignInRequired)));
        let auth_required = Some(TurnTerminalReasonProjection {
            kind: TurnTerminalReason::AuthRequired,
            message: Some(NOTICE.to_owned()),
            remediation: Some(REMEDIATION.to_owned()),
            resets_at_ms: None,
        });
        assert_eq!(
            terminal_reason(&live.database, &live.project_id, &live.chat_id, &turn_id),
            (TurnState::Failed, auth_required.clone()),
            "the refusal settles the turn before Sage releases the runtime"
        );

        let _response = mailbox.submit_worker(WorkerCommand::Shutdown).unwrap();
        let Some(ControlMessage::Worker(envelope)) = mailbox
            .wait_next_until(None, context.clock.as_ref())
            .unwrap()
        else {
            panic!("queued shutdown")
        };
        let teardown = state.teardown_outcome();
        let exit = super::super::live_runner::requested_shutdown(state, envelope);
        let release = terminal_detail::runtime_lost(exit.reason, teardown, None);
        live.journal
            .enqueue_one(
                JournalLane::Control,
                StoreMutation::RecoverRuntimeAfterZero(RecoverRuntimeCommand {
                    project_id: live.project_id.clone(),
                    chat_id: live.chat_id.clone(),
                    session_id: live.started.session_id.clone(),
                    runtime_epoch: live.epoch,
                    terminal_reason: release,
                    now_millis: live.now_millis + 4,
                }),
                u64::try_from(sage_core::time::now_millis()).unwrap() + 5_000,
            )
            .unwrap()
            .committed()
            .await
            .unwrap();
        assert_eq!(
            terminal_reason(&live.database, &live.project_id, &live.chat_id, &turn_id),
            (TurnState::Failed, auth_required),
            "releasing the runtime never rewrites the refused turn's reason"
        );

        drop(exit);
        drop(context);
        live.finish();
    });
}
