use std::{
    io::Write,
    sync::{Arc, Weak},
};

use sage_acp_core::{
    AdapterCommand, AdapterEgress, EgressToken, IncrementalFrameDecoder, NoResources,
    OutboundFrame, Prompt,
    test_support::{ScriptedAdapter, idle_intent_snapshot},
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{ClientIntentId, ProjectGeneration},
};
use sage_acp_store::{DatabaseAcpStore, PrepareTurnCommand, SendObservation};

use super::*;
use crate::{
    ActivatedSession, HostPromptIntent, IdleActivationParts, LiveRuntimePort, SendCoordinator,
    process_driver::{
        BlockingStdoutReader, CompletedActivationDriverParts, DriverClock, ProcessExitWatcher,
        ProcessLivePort, ProcessOf, SystemDriverClock,
        live_runner::drive,
        test_support::cancel_dispatch_observation::support::{Authority, seed_activated_session},
    },
};

const AGENT: &str = "SAGE_TEST_AGENT";
const STOPPED: i32 = 42;

#[test]
fn an_agent_that_works_on_unless_told_to_stop_and_read_to_the_end() {
    if std::env::var_os(AGENT).is_none() {
        return;
    }
    let mut commands = std::io::stdin().lines().map_while(Result::ok).skip(1);
    if commands.next().as_deref() == Some("stop")
        && std::io::stdout().write_all(&[0; 1_000_000]).is_ok()
    {
        std::process::exit(STOPPED);
    }
    std::thread::sleep(WAIT * 3);
}

fn line_per_command() -> ScriptedAdapter {
    ScriptedAdapter::new().on_command(|_, command| {
        let (line, token) = match command {
            AdapterCommand::Cancel => ("stop", EgressToken::cancel_request(2)),
            _ => ("prompt", EgressToken::request(1)),
        };
        Ok(AdapterEgress::new(
            OutboundFrame::new(line.into()).unwrap(),
            token,
        ))
    })
}

#[test]
fn quitting_tells_a_working_agent_to_stop_so_it_leaves_before_the_grace_ends() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    let root = sage_test_support::temp_dir::TestTempDir::new("sage-quit-running-turn");
    let seeded = sage_core::rt::block_on(seed_activated_session(
        root.path(),
        "chat-quit",
        "Quit",
        "quit-journal",
        "binding-test",
        "11",
        "22",
        "intent-start",
        "intent-activate",
        "external-session",
        |db| DatabaseAcpStore::new(db.clone()),
    ));
    let owner = seeded.owner;
    let agent = format!(
        "{} {}::an_agent_that_works_on_unless_told_to_stop_and_read_to_the_end --exact",
        std::env::current_exe().unwrap().display(),
        module_path!().split_once("::").unwrap().1,
    );
    #[cfg(windows)]
    let agent = sage_acp_core::launch_script_for_test(
        owner.runtime_epoch.get(),
        &format!("set {AGENT}=1&& {agent}"),
    );
    #[cfg(not(windows))]
    let agent = sage_acp_core::launch_shell_for_test(
        owner.runtime_epoch.get(),
        &format!("{AGENT}=1 exec {agent}"),
    );
    let (stdin, mut stdout, control) = agent.into_parts();
    let mut started = Vec::new();
    while !started.ends_with(b"running 1 test\n") {
        let mut byte = [0];
        assert_eq!(stdout.read(&mut byte).unwrap(), 1);
        started.extend(byte);
    }
    let clock = Arc::new(SystemDriverClock) as Arc<dyn DriverClock>;
    let mailbox = Arc::new(DriverMailbox::new().unwrap());
    let context = FirstTurnWorkerContext {
        owner: owner.clone(),
        coordinator: SendCoordinator::new(
            Arc::new(Authority(idle_intent_snapshot(
                &owner,
                seeded.ready_projection_revision,
            ))),
            seeded.journal.clone(),
            seeded.publisher.clone(),
        ),
        journal: seeded.journal.clone(),
        publisher: seeded.publisher,
        clock: Arc::clone(&clock),
        mailbox: Arc::clone(&mailbox),
        session_recovery: Some(seeded.sessions),
        zero_sequence: std::sync::atomic::AtomicU64::new(0),
    };
    let idle = FirstTurnWorkerState::Idle(Box::new(CompletedActivationDriverParts::<
        ProcessOf<_, _, _, _>,
    > {
        parts: IdleActivationParts::new(
            line_per_command(),
            seeded.activation_journal,
            NoResources,
            ActivatedSession::for_test(
                owner.clone(),
                [0x11; 32],
                seeded.external_session,
                seeded.capabilities,
            ),
        ),
        idle_decoder: IncrementalFrameDecoder::new(),
        transport: stdin,
        control: control.clone(),
        owner: owner.clone(),
        clock,
    }));
    let read_into = Arc::clone(&mailbox);
    let mut reader = BoundedThread::spawn("quit-stdout", move || {
        BlockingStdoutReader::new(stdout).run(&read_into);
    })
    .unwrap();
    let (watched, signals) = (control.clone(), Arc::clone(&mailbox));
    let mut watcher = BoundedThread::spawn("quit-exit", move || {
        ProcessExitWatcher::new(watched).run(&signals);
    })
    .unwrap();
    let mut port = ProcessLivePort::new(
        owner.clone(),
        Arc::clone(&mailbox),
        Arc::new(|_| panic!("quitting must not abort the runner")),
    );
    let prompt = HostPromptIntent {
        command: PrepareTurnCommand {
            project_id: owner.project_id.clone(),
            project_generation: ProjectGeneration::ZERO,
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            expected_projection_revision: seeded.ready_projection_revision,
            client_intent_id: ClientIntentId::parse("intent-quit-turn").unwrap(),
            prompt: Prompt::new("prompt", "keep working").unwrap(),
            now_millis: seeded.now_millis + 3,
        },
        access_mode: SessionAccessMode::ReadOnly,
    };
    let quitting = std::thread::spawn(move || {
        let turn_id = port.prepare_prompt(&prompt).unwrap();
        port.dispatch_prompt(&owner, &turn_id).unwrap();
        port.observe_send(&owner, &turn_id, SendObservation::CompleteBytes)
            .unwrap();
        let asked = Instant::now();
        port.shutdown(asked + WAIT).unwrap();
        (turn_id, asked)
    });

    let exit = sage_core::rt::block_on(drive(idle, &context, Weak::new()));
    let (retained, recovered) = finish(
        exit,
        &mailbox,
        &control,
        &mut reader,
        &mut watcher,
        Instant::now() + WAIT,
        &context,
    );

    let (turn_id, asked) = quitting.join().unwrap();
    assert!(
        asked.elapsed() < EXIT_GRACE,
        "the agent was not told to stop, or not read to the end, and worked on until it was killed"
    );
    assert_eq!(control.native_exit_code_if_exited().unwrap(), Some(STOPPED));
    assert!(retained.is_none());
    assert!(recovered);
    let reason: String = seeded
        .database
        .connection()
        .query_row(
            "SELECT kind FROM acp_turn_terminal_reasons WHERE turn_id=?1",
            [turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reason, "appClosed");
    drop(context);
    drop(seeded.scheduler);
    seeded.journal_task.finish();
}
