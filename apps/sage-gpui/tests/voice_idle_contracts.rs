use std::io::{stdin, stdout};
use std::time::{Duration, Instant};

use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_voice::{VOICE_WORKER_ARG, WorkerCommand, WorkerEvent, read_frame, write_frame};

fn speak_the_own_process_id() {
    let (mut commands, mut events) = (stdin().lock(), stdout().lock());
    while let Ok(Some(command)) = read_frame(&mut commands) {
        let WorkerCommand::StopSession { session_id, .. } = command else {
            continue;
        };
        let text = WorkerEvent::Final {
            session_id: session_id.clone(),
            utterance_id: 1,
            text: std::process::id().to_string(),
        };
        let reason = "stopped".to_owned();
        let ended = WorkerEvent::SessionEnded { session_id, reason };
        for event in [text, ended] {
            write_frame(&mut events, &event).expect("answer Sage");
        }
    }
}

fn dictate(runtime: &BackendRuntime) -> String {
    let mut events = runtime.subscribe();
    let session = runtime.start_voice_dictation("chat".into()).expect("start");
    std::thread::sleep(Duration::from_millis(500));
    runtime.stop_voice_dictation(true);
    let (mut worker, deadline) = (String::new(), Instant::now() + Duration::from_secs(10));
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(BackendEvent::VoiceDictationEvent { text, .. }) => worker = text,
            Ok(BackendEvent::VoiceDictationEnded { session_id, error }) => {
                assert_eq!((session_id, error), (session, None));
                return worker;
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("the dictation did not end");
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some(VOICE_WORKER_ARG) {
        return speak_the_own_process_id();
    }
    let profile = std::env::temp_dir().join(format!("sage-voice-idle-{}", uuid::Uuid::new_v4()));
    let voice = sage_voice::VoicePaths::new(profile.join("voice"));
    let ort = sage_voice::current_ort_runtime_spec().expect("voice runs on this platform");
    let models = sage_voice::PARAKEET_V3_FILES.iter();
    let models = models.map(|spec| (voice.model_file(spec.filename), spec.expected_bytes));
    for (path, bytes) in models.chain([(voice.ort_library_path(ort), ort.expected_bytes)]) {
        std::fs::create_dir_all(path.parent().expect("folder")).expect("make the folder");
        let file = std::fs::File::create(path).expect("make the file");
        file.set_len(bytes).expect("size the file");
    }
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");

    let first = dictate(&runtime);
    assert!(!first.is_empty());
    assert_eq!(dictate(&runtime), first, "the loaded model is used again");
    let mut again = (0..10).map(|_| {
        runtime.set_voice_idle_unload(Some(0));
        dictate(&runtime)
    });
    let second = again.find(|worker| *worker != first);
    let second = second.expect("the idle worker is ended");
    let mut preferences = runtime.settings().voice_preferences().expect("read");
    preferences.idle_unload_secs = Some(0);
    runtime
        .settings()
        .set_voice_preferences(preferences)
        .expect("save");
    let mut again = (0..10).map(|_| dictate(&runtime));
    let ended = again.any(|worker| worker != second);
    assert!(ended, "nothing is kept");

    runtime.shutdown_background_workers();
    let _ = std::fs::remove_dir_all(&profile);
}
