use super::*;

#[test]
fn committed_cancellation_is_an_intentional_shutdown_before_terminal_acknowledgement() {
    sage_test_support::test_wait::guarded("committed cancellation shutdown", async {
        let fixture = prepare_first_turn_fixture().await;
        let adapter = sequenced_adapter(
            [0x11; 32],
            fixture.epoch,
            fixture.started.session_id.clone(),
            fixture.external_session.clone(),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(Mutex::new(VecDeque::from([TurnState::Cancelled]))),
        );
        let (live, completed) = fixture.into_completed(
            adapter,
            Transport(Mutex::new(VecDeque::new())),
            default_no_control(),
        );
        let (mailbox, context) = live.idle_worker_context();
        let state = FirstTurnWorkerState::Idle(Box::new(completed));
        let (state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            live.prepare_prompt_cmd(ClientIntentId::new(), "cancel this turn", 3),
        )
        .await;
        let WorkerReply::Prepared(turn_id) = reply.unwrap() else {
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
        reply.unwrap();
        let (state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            WorkerCommand::ObserveSend {
                owner: live.owner.clone(),
                turn_id: turn_id.clone(),
                observation: sage_acp_store::SendObservation::CompleteBytes,
            },
        )
        .await;
        reply.unwrap();
        let (state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            WorkerCommand::BeginCancel(HostCancelIntent {
                owner: live.owner.clone(),
                turn_id: turn_id.clone(),
                client_intent_id: ClientIntentId::new(),
                now_millis: live.now_millis + 4,
            }),
        )
        .await;
        reply.unwrap();
        mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
        let FirstTurnWorkerState::Active(mut active) = state else {
            panic!("active turn")
        };
        active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
        assert_eq!(active.turn.dispatch.state(), TurnState::Cancelling);
        let committed: String = live
            .database
            .connection()
            .query_row(
                "SELECT state FROM turns WHERE id=?1",
                [turn_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(committed, "cancelled");

        let _response = mailbox.submit_worker(WorkerCommand::Shutdown).unwrap();
        let Some(ControlMessage::Worker(envelope)) = mailbox
            .wait_next_until(None, context.clock.as_ref())
            .unwrap()
        else {
            panic!("queued shutdown")
        };
        let exit = super::super::live_runner::requested_shutdown(
            FirstTurnWorkerState::Active(active),
            envelope,
        );
        assert_eq!(
            exit.reason,
            TreeExit::Cancelled,
            "a durably cancelled turn must not trigger failed-epoch recovery"
        );
        drop(exit);

        let _closed_resp = mailbox.submit_worker(WorkerCommand::Shutdown).unwrap();
        let Some(ControlMessage::Worker(closed_env)) = mailbox
            .wait_next_until(None, context.clock.as_ref())
            .unwrap()
        else {
            panic!("queued idle-park shutdown")
        };
        let closed_exit =
            super::super::live_runner::requested_shutdown(TestWorkerState::Closed, closed_env);
        assert_eq!(
            closed_exit.reason,
            TreeExit::Cancelled,
            "an explicit shutdown of an already-closed idle worker must be Cancelled, not ParentShutdown"
        );
        drop(closed_exit);
        drop(context);
        live.finish();
    });
}
