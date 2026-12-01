//! Out-of-process `--voice-worker` supervisor. Owns the single worker child
//! process, its bounded stdio IPC channel, idle-unload tracking, and teardown.

use std::io::BufReader;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_voice::{
    VOICE_WORKER_ARG, VoicePaths, WorkerCommand, WorkerEvent, current_ort_runtime_spec, read_frame,
    write_frame,
};
use serde::Serialize;
use tauri::AppHandle;

use super::supervisor_events::{PendingReplies, fail_all_pending, route_worker_event};

const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const RPC_TIMEOUT: Duration = Duration::from_secs(10);

struct RunningWorker {
    child: Child,
    stdin: ChildStdin,
    model_loaded: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerRuntimeInfo {
    pub worker_running: bool,
    pub model_loaded: bool,
    pub worker_pid: Option<u32>,
    pub idle_seconds: Option<u64>,
}

pub(crate) struct WorkerSupervisor {
    inner: Mutex<SupervisorInner>,
    pending: Arc<Mutex<PendingReplies>>,
}

struct SupervisorInner {
    worker: Option<RunningWorker>,
    active_session: Option<String>,
    mic_test_active: bool,
    last_activity: Option<Instant>,
}

impl Default for WorkerSupervisor {
    fn default() -> Self {
        Self {
            inner: Mutex::new(SupervisorInner {
                worker: None,
                active_session: None,
                mic_test_active: false,
                last_activity: None,
            }),
            pending: Arc::new(Mutex::new(PendingReplies::default())),
        }
    }
}

impl WorkerSupervisor {
    pub(crate) fn runtime_info(&self) -> WorkerRuntimeInfo {
        let mut guard = self.lock_inner();
        guard.reap_if_exited();
        let worker_running = guard.worker.is_some();
        let model_loaded = guard.worker.as_ref().is_some_and(|w| w.model_loaded);
        let worker_pid = guard.worker.as_ref().map(|w| w.child.id());
        let idle_seconds =
            if worker_running && guard.active_session.is_none() && !guard.mic_test_active {
                guard.last_activity.map(|at| at.elapsed().as_secs())
            } else {
                None
            };
        WorkerRuntimeInfo {
            worker_running,
            model_loaded,
            worker_pid,
            idle_seconds,
        }
    }

    pub(crate) fn ensure_loaded(&self, app: &AppHandle, paths: &VoicePaths) -> Result<(), String> {
        let ort = current_ort_runtime_spec().ok_or_else(|| {
            "Offline voice dictation is not supported on this architecture.".to_owned()
        })?;
        if !paths.is_ready_fast(ort) {
            return Err("Offline voice model is not downloaded yet.".into());
        }
        let rx = {
            let mut guard = self.lock_inner();
            guard.reap_if_exited();
            if guard.worker.as_ref().is_some_and(|w| w.model_loaded) {
                guard.last_activity = Some(Instant::now());
                return Ok(());
            }
            if guard.worker.is_none() {
                let worker = spawn_worker(app, Arc::clone(&self.pending))?;
                guard.worker = Some(worker);
            }
            let (tx, rx) = mpsc::sync_channel(1);
            self.lock_pending().loaded = Some(tx);
            let cmd = WorkerCommand::Load {
                model_dir: paths.model_dir(),
                ort_lib_path: paths.ort_library_path(ort),
            };
            if let Err(err) = guard.send(&cmd) {
                self.lock_pending().loaded = None;
                guard.kill_worker();
                return Err(err);
            }
            rx
        };

        let result = rx
            .recv_timeout(LOAD_TIMEOUT)
            .map_err(|_| "Voice worker timed out while loading Parakeet model.".to_owned())?;
        let mut guard = self.lock_inner();
        match result {
            Ok(_) => {
                if let Some(worker) = guard.worker.as_mut() {
                    worker.model_loaded = true;
                }
                guard.last_activity = Some(Instant::now());
                Ok(())
            }
            Err(err) => {
                guard.kill_worker();
                Err(err)
            }
        }
    }

    pub(crate) fn start_session(
        &self,
        app: &AppHandle,
        paths: &VoicePaths,
        session_id: String,
        device_id: Option<String>,
    ) -> Result<(), String> {
        self.ensure_loaded(app, paths)?;
        let mut guard = self.lock_inner();
        guard.mic_test_active = false;
        guard.active_session = Some(session_id.clone());
        guard.last_activity = Some(Instant::now());
        guard.send(&WorkerCommand::StartSession {
            session_id,
            device_id,
        })
    }

    pub(crate) fn seal_utterance(&self, session_id: &str) -> Result<(), String> {
        let mut guard = self.lock_inner();
        if guard.active_session.as_deref() != Some(session_id) {
            return Ok(());
        }
        guard.last_activity = Some(Instant::now());
        guard.send(&WorkerCommand::SealUtterance {
            session_id: session_id.to_owned(),
        })
    }

    pub(crate) fn stop_session(
        &self,
        session_id: &str,
        flush: bool,
        idle_unload_secs: Option<u32>,
    ) -> Result<(), String> {
        let wait_rx = {
            let mut guard = self.lock_inner();
            if guard.active_session.as_deref() != Some(session_id) {
                return Ok(());
            }
            let rx = if flush {
                let (tx, rx) = mpsc::sync_channel(1);
                self.lock_pending().session_ended = Some((session_id.to_owned(), tx));
                Some(rx)
            } else {
                None
            };
            let _ = guard.send(&WorkerCommand::StopSession {
                session_id: session_id.to_owned(),
                flush,
            });
            guard.active_session = None;
            guard.last_activity = Some(Instant::now());
            rx
        };
        if let Some(rx) = wait_rx {
            let _ = rx.recv_timeout(Duration::from_secs(5));
            self.lock_pending().session_ended = None;
        }
        if idle_unload_secs == Some(0) {
            self.unload_now();
        }
        Ok(())
    }

    pub(crate) fn start_mic_test(
        &self,
        app: &AppHandle,
        device_id: Option<String>,
    ) -> Result<(), String> {
        let mut guard = self.lock_inner();
        guard.reap_if_exited();
        if guard.active_session.is_some() {
            return Err("Stop active dictation before running a microphone test.".into());
        }
        if guard.worker.is_none() {
            let worker = spawn_worker(app, Arc::clone(&self.pending))?;
            guard.worker = Some(worker);
        }
        guard.mic_test_active = true;
        guard.last_activity = Some(Instant::now());
        guard.send(&WorkerCommand::StartMicTest { device_id })
    }

    pub(crate) fn stop_mic_test(&self) {
        let mut guard = self.lock_inner();
        if !guard.mic_test_active {
            return;
        }
        guard.mic_test_active = false;
        guard.last_activity = Some(Instant::now());
        let _ = guard.send(&WorkerCommand::StopMicTest);
        if guard.worker.as_ref().is_some_and(|w| !w.model_loaded) {
            guard.kill_worker();
        }
    }

    #[allow(dead_code)]
    pub(crate) fn transcribe_wav(
        &self,
        app: &AppHandle,
        paths: &VoicePaths,
        wav_path: std::path::PathBuf,
    ) -> Result<(String, u64), String> {
        self.ensure_loaded(app, paths)?;
        let rx = {
            let mut guard = self.lock_inner();
            let (tx, rx) = mpsc::sync_channel(1);
            self.lock_pending().wav = Some(tx);
            guard.last_activity = Some(Instant::now());
            guard.send(&WorkerCommand::TranscribeWav { wav_path })?;
            rx
        };
        rx.recv_timeout(RPC_TIMEOUT)
            .map_err(|_| "Timed out waiting for WAV transcription.".to_owned())?
    }

    pub(crate) fn sweep_idle(&self, idle_unload_secs: Option<u32>) -> bool {
        let Some(timeout_secs) = idle_unload_secs else {
            return false;
        };
        let mut guard = self.lock_inner();
        guard.reap_if_exited();
        if guard.worker.is_none() || guard.active_session.is_some() || guard.mic_test_active {
            return false;
        }
        let elapsed = guard
            .last_activity
            .map_or(Duration::ZERO, |at| at.elapsed());
        if elapsed >= Duration::from_secs(u64::from(timeout_secs)) {
            guard.kill_worker();
            return true;
        }
        false
    }

    pub(crate) fn unload_now(&self) {
        let mut guard = self.lock_inner();
        guard.active_session = None;
        guard.mic_test_active = false;
        guard.kill_worker();
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, SupervisorInner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_pending(&self) -> std::sync::MutexGuard<'_, PendingReplies> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl SupervisorInner {
    fn send(&mut self, cmd: &WorkerCommand) -> Result<(), String> {
        let Some(worker) = self.worker.as_mut() else {
            return Err("Voice worker process is not running.".into());
        };
        write_frame(&mut worker.stdin, cmd)
            .map_err(|err| format!("Failed to communicate with voice worker: {err}"))
    }

    fn reap_if_exited(&mut self) {
        let exited = self
            .worker
            .as_mut()
            .is_some_and(|w| matches!(w.child.try_wait(), Ok(Some(_)) | Err(_)));
        if exited {
            self.worker = None;
            self.active_session = None;
            self.mic_test_active = false;
        }
    }

    fn kill_worker(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            let _ = write_frame(&mut worker.stdin, &WorkerCommand::Shutdown);
            drop(worker.stdin);
            let deadline = Instant::now() + Duration::from_millis(250);
            loop {
                match worker.child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() >= deadline => {
                        let _ = worker.child.kill();
                        let _ = worker.child.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(15)),
                }
            }
        }
        self.last_activity = None;
    }
}

fn spawn_worker(
    app: &AppHandle,
    pending: Arc<Mutex<PendingReplies>>,
) -> Result<RunningWorker, String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("Could not resolve Sage executable path: {err}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg(VOICE_WORKER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to start offline voice worker: {err}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Voice worker stdin unavailable.".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Voice worker stdout unavailable.".to_owned())?;

    let app_handle = app.clone();
    std::thread::Builder::new()
        .name("sage-voice-reader".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(event)) = read_frame::<WorkerEvent>(&mut reader) {
                route_worker_event(&app_handle, &pending, event);
            }
            fail_all_pending(&pending);
        })
        .map_err(|err| format!("Failed to spawn voice worker reader thread: {err}"))?;

    Ok(RunningWorker {
        child,
        stdin,
        model_loaded: false,
    })
}
