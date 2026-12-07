use super::*;

#[test]
fn queued_steer_overtaken_by_cancel_never_writes() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut fixture = prepare_first_turn_fixture().await;
        fixture.capabilities.active_turn_steer = true;
        let writes = Arc::new(AtomicUsize::new(0));
        let (live, completed) = fixture.into_completed(
            first_turn_adapter(Arc::new(AtomicUsize::new(0)), None, None),
            CancelTransport {
                writes: Arc::clone(&writes),
            },
            default_no_control(),
        );
        let (mailbox, context) = live.idle_worker_context();
        let state = FirstTurnWorkerState::Idle(Box::new(completed));
        let (state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            live.prepare_prompt_cmd(
                ClientIntentId::parse("intent-steer-cancel-turn").unwrap(),
                "start",
                3,
            ),
        )
        .await;
        let WorkerReply::Prepared(turn_id) = reply.unwrap() else {
            panic!("prompt was not prepared")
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
        assert!(matches!(reply, Ok(WorkerReply::Write(LiveWrite::Complete))));
        let (mut state, reply) = submit_worker_step(
            &mailbox,
            &context,
            state,
            WorkerCommand::ObserveSend {
                owner: live.owner.clone(),
                turn_id: turn_id.clone(),
                observation: sage_acp_store::store::SendObservation::CompleteBytes,
            },
        )
        .await;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));

        let (completion_send, completion_receive) = mpsc::sync_channel(2);
        let steer = mailbox
            .submit_worker(WorkerCommand::Steer {
                intent: crate::HostSteerIntent {
                    owner: live.owner.clone(),
                    turn_id: turn_id.clone(),
                    prompt: Prompt::new("prompt", "must not steer").unwrap(),
                    client_message_id: RequiredText::new("client", "steer-after-cancel").unwrap(),
                },
                completion: crate::SteerCompletionSink::new(move |result| {
                    let _ = completion_send.send(result);
                }),
            })
            .unwrap();
        let cancel = HostCancelIntent {
            owner: live.owner.clone(),
            turn_id,
            client_intent_id: ClientIntentId::parse("intent-steer-cancel").unwrap(),
            now_millis: live.now_millis + 4,
        };
        let begin_cancel = mailbox
            .submit_worker(WorkerCommand::BeginCancel(cancel.clone()))
            .unwrap();
        state = handle_next(state, &context).await;
        assert!(matches!(
            begin_cancel.recv().unwrap(),
            Ok(WorkerReply::Unit)
        ));
        let before_steer = writes.load(Ordering::SeqCst);
        state = handle_next(state, &context).await;
        assert!(matches!(steer.recv().unwrap(), Err(HostError::Intent)));
        assert_eq!(completion_receive.recv().unwrap(), Err(HostError::Intent));
        assert!(matches!(
            completion_receive.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert_eq!(writes.load(Ordering::SeqCst), before_steer);

        drop(state);
        drop(context);
        live.finish();
    });
}

async fn handle_next(
    state: FirstTurnWorkerState<Adapter, Mapper, CancelTransport, NoChildProcessControl>,
    context: &FirstTurnWorkerContext<Authority>,
) -> FirstTurnWorkerState<Adapter, Mapper, CancelTransport, NoChildProcessControl> {
    let message = context
        .mailbox
        .wait_next_until(None, context.clock.as_ref())
        .unwrap()
        .expect("worker command");
    let ControlMessage::Worker(envelope) = message else {
        panic!("expected worker command")
    };
    state.handle(context, envelope).await
}
