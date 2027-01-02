//! Voice worker process lifecycle, graceful shutdown, and idle model reclamation (`#1441`).

use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use sage_voice::{OrtRuntimeSpec, VoiceModel, VoicePaths, WorkerCommand, write_frame};

use super::{VoiceManager, launch_worker_process, lock_or_recover};

const GRACEFUL_SHUTDOWN_WAIT: Duration = Duration::from_millis(250);

pub(super) struct Worker {
    child: Child,
    loaded_from: Option<PathBuf>,
    pub(super) loaded_model_id: Option<String>,
    pub(super) stdin: ChildStdin,
}

#[derive(Default)]
pub(super) struct IdleWorker {
    free_after: Option<Duration>,
    kept: Option<KeptWorker>,
}

impl IdleWorker {
    pub(super) fn loaded_model_id(&self) -> Option<String> {
        self.kept
            .as_ref()
            .and_then(|k| k.worker.loaded_model_id.clone())
    }
}

struct KeptWorker {
    last_session: String,
    worker: Worker,
    stdout: ChildStdout,
    since: Instant,
}

impl Worker {
    fn launch() -> Result<(Self, ChildStdout), String> {
        let mut child = launch_worker_process()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "sage-voice worker stdin unavailable.".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "sage-voice worker stdout unavailable.".to_owned())?;
        let worker = Self {
            child,
            loaded_from: None,
            loaded_model_id: None,
            stdin,
        };
        Ok((worker, stdout))
    }

    fn start_session(
        &mut self,
        paths: &VoicePaths,
        ort: OrtRuntimeSpec,
        model: VoiceModel,
        session_id: &str,
        device_id: Option<String>,
    ) -> Result<(), String> {
        let model_dir = (paths.installed_dir(&model))
            .ok_or_else(|| format!("The files of {} are gone.", model.name))?;
        if (self.loaded_from.as_ref()).is_some_and(|loaded| *loaded != model_dir) {
            return Err("The worker holds another voice model.".to_owned());
        }
        let start = WorkerCommand::StartSession {
            session_id: session_id.to_owned(),
            device_id,
        };
        write_frame(&mut self.stdin, &start)
            .map_err(|err| format!("Could not start voice capture: {err}"))?;
        let load = WorkerCommand::Load {
            model_id: model.id.to_owned(),
            model_dir: model_dir.clone(),
            ort_lib_path: paths.ort_library_path(ort),
        };
        write_frame(&mut self.stdin, &load)
            .map_err(|err| format!("Could not load voice model: {err}"))?;
        self.loaded_from = Some(model_dir);
        self.loaded_model_id = Some(model.id.to_owned());
        Ok(())
    }

    /// Sends `WorkerCommand::Shutdown` and waits boundedly before falling back to `kill()` (`#1441`).
    pub(super) fn shutdown_gracefully(&mut self) {
        let _ = write_frame(&mut self.stdin, &WorkerCommand::Shutdown);
        let deadline = Instant::now() + GRACEFUL_SHUTDOWN_WAIT;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl VoiceManager {
    pub(super) fn start_worker(
        &self,
        paths: &VoicePaths,
        ort: OrtRuntimeSpec,
        model: VoiceModel,
        session_id: &str,
        device_id: Option<String>,
    ) -> Result<(Worker, ChildStdout), String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Sage is shutting down.".to_owned());
        }
        if let Some(KeptWorker {
            mut worker, stdout, ..
        }) = self.take_idle_worker()
        {
            let still_runs = matches!(worker.child.try_wait(), Ok(None));
            let device_id = device_id.clone();
            if still_runs
                && worker
                    .start_session(paths, ort, model, session_id, device_id)
                    .is_ok()
            {
                return Ok((worker, stdout));
            }
            worker.shutdown_gracefully();
        }
        let (mut worker, stdout) = Worker::launch()?;
        if self.shutting_down.load(Ordering::Acquire) {
            worker.shutdown_gracefully();
            return Err("Sage is shutting down.".to_owned());
        }
        if let Err(error) = worker.start_session(paths, ort, model, session_id, device_id) {
            worker.shutdown_gracefully();
            return Err(error);
        }
        Ok((worker, stdout))
    }

    pub(super) fn is_dictating_in(&self, session_id: &str) -> bool {
        let dictation = lock_or_recover(&self.dictation);
        (dictation.as_ref()).is_some_and(|active| active.session_id == session_id)
    }

    pub(super) fn take_worker_of(&self, session_id: &str) -> Option<Worker> {
        let mut dictation = lock_or_recover(&self.dictation);
        if dictation
            .as_ref()
            .is_some_and(|d| d.session_id == session_id)
        {
            return dictation.take()?.worker;
        }
        drop(dictation);
        lock_or_recover(&self.ending).remove(session_id)
    }

    pub(super) fn keep_idle(&self, last_session: String, mut worker: Worker, stdout: ChildStdout) {
        if self.shutting_down.load(Ordering::Acquire) {
            worker.shutdown_gracefully();
            return;
        }
        let kept = KeptWorker {
            last_session,
            worker,
            stdout,
            since: Instant::now(),
        };
        let older = lock_or_recover(&self.idle).kept.replace(kept);
        self.idle_changed.notify_all();
        if let Some(mut older) = older {
            older.worker.shutdown_gracefully();
        }
    }

    pub(super) fn free_after_idle_time(&self, last_session: &str) {
        let mut idle = lock_or_recover(&self.idle);
        loop {
            if self.shutting_down.load(Ordering::Acquire) {
                break;
            }
            let kept = idle.kept.as_ref();
            let Some(kept) = kept.filter(|kept| kept.last_session == last_session) else {
                return;
            };
            let idle_for = kept.since.elapsed();
            idle = match idle.free_after {
                None => self
                    .idle_changed
                    .wait(idle)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(limit) if idle_for < limit => {
                    let left = limit - idle_for;
                    let woken = self.idle_changed.wait_timeout(idle, left);
                    woken.unwrap_or_else(PoisonError::into_inner).0
                }
                Some(_) => break,
            };
        }
        let kept = idle.kept.take();
        drop(idle);
        if let Some(mut kept) = kept {
            kept.worker.shutdown_gracefully();
        }
    }

    pub(super) fn set_idle_time(&self, seconds: Option<u32>) {
        let limit = seconds.map(|seconds| Duration::from_secs(seconds.into()));
        lock_or_recover(&self.idle).free_after = limit;
        self.idle_changed.notify_all();
    }

    fn take_idle_worker(&self) -> Option<KeptWorker> {
        let kept = lock_or_recover(&self.idle).kept.take();
        self.idle_changed.notify_all();
        kept
    }

    pub(super) fn free_idle_worker(&self) {
        if let Some(mut kept) = self.take_idle_worker() {
            kept.worker.shutdown_gracefully();
        }
    }

    pub(super) fn free_all_workers(self: &Arc<Self>) {
        self.stop_dictation(false);
        let ending = std::mem::take(&mut *lock_or_recover(&self.ending));
        for mut worker in ending.into_values() {
            worker.shutdown_gracefully();
        }
        self.free_idle_worker();
    }

    pub(in crate::runtime) fn shutdown_all_workers(self: &Arc<Self>) {
        self.shutting_down.store(true, Ordering::Release);
        self.idle_changed.notify_all();
        self.free_all_workers();
    }
}

impl crate::runtime::BackendRuntime {
    pub fn delete_voice_model(&self, model: VoiceModel) -> sage_core::error::AppResult<()> {
        let preferences = self.settings().voice_preferences().unwrap_or_default();
        self.cancel_voice_download();
        self.inner.voice.free_all_workers();
        sage_voice::delete_model(&self.inner.voice.paths(&preferences), &model).map_err(|err| {
            sage_core::error::AppError::InvalidRequest(format!(
                "Could not delete {}: {err}",
                model.name
            ))
        })
    }

    pub fn release_voice_folder(&self, preferences: &sage_workbench_store::VoicePreferences) {
        let voice = &self.inner.voice;
        voice.free_idle_worker();
        if voice.has_active_worker() || lock_or_recover(&voice.download_cancel).is_some() {
            return;
        }
        if let Err(error) = sage_voice::delete_unused_engine(&voice.paths(preferences)) {
            tracing::warn!(%error, "the unused voice engine could not be deleted");
        }
    }
}
