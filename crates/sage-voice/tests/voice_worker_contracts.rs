use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use cpal::ErrorKind;
use sage_voice::{
    CaptureFeed, SoundSource, VOICE_WORKER_ARG, VoiceError, WorkerCommand, WorkerEvent, read_frame,
    run_stdio_worker_with_source_if_requested, write_frame,
};

fn glitching_tone(_: Option<&str>, feed: CaptureFeed) -> Result<SoundSource, VoiceError> {
    let (mut on_samples, mut on_error) = feed.callbacks(48_000, 1);
    let (open, closed): (Sender<()>, _) = channel();
    std::thread::spawn(move || {
        while closed.recv_timeout(Duration::from_millis(10)) == Err(RecvTimeoutError::Timeout) {
            on_samples(&[0.25; 480]);
            on_error(cpal::Error::new(ErrorKind::Xrun));
        }
    });
    Ok(Box::new(open))
}

fn send(stdin: &mut impl Write, command: WorkerCommand) {
    write_frame(stdin, &command).expect("send to the worker");
}

fn hear(stdout: &mut impl Read, levels: usize) {
    for _ in 0..levels {
        let event = read_frame(stdout).expect("read from the worker");
        assert!(
            matches!(event, Some(WorkerEvent::AudioLevel { .. })),
            "a glitch must not end the session: {event:?}"
        );
    }
}

fn end_reason(stdout: &mut impl Read) -> String {
    loop {
        match read_frame(stdout).expect("read from the worker") {
            Some(WorkerEvent::AudioLevel { .. }) => {}
            Some(WorkerEvent::SessionEnded { reason, .. }) => return reason,
            other => panic!("expected the end of the session, got {other:?}"),
        }
    }
}

fn main() {
    run_stdio_worker_with_source_if_requested(glitching_tone);

    let mut worker = Command::new(std::env::current_exe().expect("own path"))
        .arg(VOICE_WORKER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the worker");
    let mut stdin = worker.stdin.take().expect("stdin");
    let mut stdout = worker.stdout.take().expect("stdout");
    for (session_id, flush, reason) in [("first", true, "stopped"), ("second", false, "cancelled")]
    {
        send(
            &mut stdin,
            WorkerCommand::StartSession {
                session_id: session_id.into(),
                device_id: None,
            },
        );
        hear(&mut stdout, 20);
        send(
            &mut stdin,
            WorkerCommand::StopSession {
                session_id: session_id.into(),
                flush,
            },
        );
        assert_eq!(end_reason(&mut stdout), reason);
    }
    send(&mut stdin, WorkerCommand::Shutdown);
    assert!(worker.wait().expect("worker ends").success());
}
