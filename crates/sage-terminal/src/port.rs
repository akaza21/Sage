use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId};

use crate::{
    authority::TerminalAuthority,
    backend::{TerminalFactory, TerminalProcess, TerminalSpawnFailure},
    output::TerminalOutputBuffer,
    types::{
        CreatedTerminal, INPUT_BYTES, MAX_REMOTE_WRITE_BATCH_BYTES, TerminalError, TerminalHandle,
        TerminalOutputPage, TerminalRevision, TerminalScope, TerminalSessionId, split_input_chunks,
        validate_dimensions,
    },
};

/// How long a read waits for new output before answering with none, so the
/// renderer's long poll returns well inside any IPC timeout.
const LONG_POLL: Duration = Duration::from_secs(25);

struct ReaderPermit(Arc<AtomicBool>);

impl ReaderPermit {
    fn acquire(busy: Arc<AtomicBool>) -> Result<Self, TerminalError> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| TerminalError::Busy)?;
        Ok(Self(busy))
    }
}

impl Drop for ReaderPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct Session {
    scope: TerminalScope,
    revision: TerminalRevision,
    output: TerminalOutputBuffer,
    reader_busy: Arc<AtomicBool>,
    process: Box<dyn TerminalProcess>,
}

pub struct TerminalSessionPort {
    factory: Box<dyn TerminalFactory>,
    sessions: Mutex<HashMap<TerminalSessionId, Session>>,
    /// Bumped by every `shutdown`, so a create whose shell was still
    /// spawning (with `sessions` unlocked) learns it was missed.
    shutdowns: AtomicU64,
}

impl std::fmt::Debug for TerminalSessionPort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalSessionPort")
            .finish_non_exhaustive()
    }
}

impl Drop for TerminalSessionPort {
    fn drop(&mut self) {
        let _ = self.shutdown();
        let sessions = self
            .sessions
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (_, session) in sessions.drain() {
            std::mem::forget(session);
        }
    }
}

impl TerminalSessionPort {
    fn new(factory: Box<dyn TerminalFactory>) -> Self {
        Self {
            factory,
            sessions: Mutex::new(HashMap::new()),
            shutdowns: AtomicU64::new(0),
        }
    }

    #[cfg(feature = "test-support")]
    pub fn with_factory(factory: Box<dyn TerminalFactory>) -> Self {
        Self::new(factory)
    }

    pub fn desktop() -> Self {
        #[cfg(windows)]
        {
            Self::new(Box::new(crate::windows::ConPtyFactory))
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            Self::new(Box::new(crate::unix::UnixPtyFactory))
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            Self::new(Box::new(crate::backend::UnsupportedFactory))
        }
    }

    pub fn active_session_count(&self) -> Result<usize, TerminalError> {
        let sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        Ok(sessions.len())
    }

    pub fn session_count_for_project(
        &self,
        project: &SageProjectId,
    ) -> Result<usize, TerminalError> {
        let sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        Ok(sessions
            .values()
            .filter(|s| &s.scope.project == project)
            .count())
    }

    pub fn total_buffered_output_bytes(&self) -> Result<usize, TerminalError> {
        let sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        Ok(sessions.values().map(|s| s.output.buffered_bytes()).sum())
    }

    pub async fn create(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        columns: u16,
        rows: u16,
        shell_override: Option<&str>,
    ) -> Result<CreatedTerminal, TerminalError> {
        validate_dimensions(columns, rows)?;
        let (_lease, root) = authority.resolve_launch_root(scope).await?;
        // Spawning a shell can take a while (ConPTY on Windows), so the
        // session table stays unlocked for reads, writes and resizes of the
        // other terminals meanwhile. `_lease` holds the project transition
        // lock. Shutdown does not take that lock, so a shutdown during the
        // spawn is caught below by its counter.
        let shutdowns = self.shutdowns.load(Ordering::SeqCst);
        root.revalidate().map_err(|_| TerminalError::InvalidScope)?;
        let output = TerminalOutputBuffer::new();
        let (mut process, mut cleanup_unknown) =
            match self
                .factory
                .spawn(&root, columns, rows, output.clone(), shell_override)
            {
                Ok(process) => (process, false),
                Err(TerminalSpawnFailure::Clean(error)) => return Err(error),
                Err(TerminalSpawnFailure::Retained(process)) => (process, true),
            };
        let id = TerminalSessionId::new();
        let revision = TerminalRevision::new(1);
        let shell_path = process.shell_path().to_owned();
        let mut sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        if self.shutdowns.load(Ordering::SeqCst) != shutdowns {
            if process.terminate().is_ok() {
                return Err(TerminalError::Ended);
            }
            // Kept, like a session `terminate_matching` could not end, so the
            // next shutdown retries it.
            cleanup_unknown = true;
        }
        sessions.insert(
            id,
            Session {
                scope: scope.clone(),
                revision,
                output,
                reader_busy: Arc::new(AtomicBool::new(false)),
                process,
            },
        );
        if cleanup_unknown {
            return Err(TerminalError::Backend);
        }
        let handle = TerminalHandle { id, revision };
        Ok(CreatedTerminal { handle, shell_path })
    }

    async fn with_session<T>(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
        op: impl FnOnce(&mut Session) -> Result<T, TerminalError>,
    ) -> Result<T, TerminalError> {
        let _lease = authority
            .lock_project(&scope.project, scope.generation)
            .await?;
        let mut sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let session = sessions
            .get_mut(&handle.id)
            .ok_or(TerminalError::UnknownSession)?;
        if session.scope != *scope || session.revision != handle.revision {
            return Err(TerminalError::InvalidScope);
        }
        op(session)
    }

    async fn checked_output(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<(TerminalOutputBuffer, Arc<AtomicBool>), TerminalError> {
        let _lease = authority
            .lock_project(&scope.project, scope.generation)
            .await?;
        let sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let session = sessions
            .get(&handle.id)
            .ok_or(TerminalError::UnknownSession)?;
        if session.scope != *scope || session.revision != handle.revision {
            return Err(TerminalError::InvalidScope);
        }
        Ok((session.output.clone(), Arc::clone(&session.reader_busy)))
    }

    pub async fn write_input(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
        text: &str,
    ) -> Result<(), TerminalError> {
        if text.is_empty() || text.len() > INPUT_BYTES {
            return Err(TerminalError::InvalidInput);
        }
        self.with_session(authority, scope, handle, |s| {
            s.process.write(text.as_bytes())
        })
        .await
    }

    /// Writes up to `MAX_REMOTE_WRITE_BATCH_BYTES` in order, splitting on UTF-8
    /// boundaries into `<= INPUT_BYTES` host PTY slices with bounded backpressure retry on `Busy`.
    pub async fn write_input_batch(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
        data: &[u8],
    ) -> Result<(), TerminalError> {
        if data.is_empty() || data.len() > MAX_REMOTE_WRITE_BATCH_BYTES {
            return Err(TerminalError::InvalidInput);
        }
        const MAX_BUSY_RETRIES: u32 = 8;
        for chunk in split_input_chunks(data, INPUT_BYTES) {
            let mut attempt = 0_u32;
            loop {
                match self
                    .with_session(authority, scope, handle, |s| s.process.write(chunk))
                    .await
                {
                    Ok(()) => break,
                    Err(TerminalError::Busy) if attempt < MAX_BUSY_RETRIES => {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(5 * u64::from(attempt))).await;
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(())
    }

    pub async fn resize(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
        columns: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        validate_dimensions(columns, rows)?;
        self.with_session(authority, scope, handle, |s| {
            s.process.resize(columns, rows)
        })
        .await
    }

    pub async fn clear_at_prompt(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<bool, TerminalError> {
        self.with_session(authority, scope, handle, |s| s.process.clear_at_prompt())
            .await
    }

    pub async fn read_output(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
        cursor: u64,
        wait: bool,
    ) -> Result<TerminalOutputPage, TerminalError> {
        let (output, busy) = self.checked_output(authority, scope, handle).await?;
        let _permit = ReaderPermit::acquire(busy)?;
        let mut changed = output.subscribe();
        let first = output.page(cursor)?;
        if !wait || !first.bytes.is_empty() || first.truncated || first.exited {
            return Ok(first);
        }
        let _ = tokio::time::timeout(LONG_POLL, changed.changed()).await;
        let (current, _) = self.checked_output(authority, scope, handle).await?;
        current.page(cursor)
    }

    pub fn close_chat(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> Result<(), TerminalError> {
        self.terminate_where(|s| &s.scope.project == project && s.scope.chat.as_ref() == Some(chat))
            .map(|_| ())
    }

    pub fn project_changed(
        &self,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        self.terminate_where(|s| &s.scope.project != project || s.scope.generation != generation)
            .map(|_| ())
    }

    /// Terminates all sessions belonging to `project`, leaving terminals owned by
    /// other live projects untouched.
    pub fn close_project(&self, project: &SageProjectId) -> Result<(), TerminalError> {
        self.terminate_where(|s| &s.scope.project == project)
            .map(|_| ())
    }

    /// Terminates sessions whose project is absent from `live_projects` and returns how many ended.
    pub fn retain_projects(
        &self,
        live_projects: &HashSet<SageProjectId>,
    ) -> Result<usize, TerminalError> {
        self.terminate_where(|s| !live_projects.contains(&s.scope.project))
    }

    /// Reaps every session whose PTY process has already exited, releasing its output buffer.
    pub fn reap_exited_sessions(&self) -> Result<usize, TerminalError> {
        self.terminate_where(|s| s.output.is_exited())
    }

    /// Releases a single session only if its process has already exited; leaves running shells alone.
    pub fn release_exited_session(
        &self,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<bool, TerminalError> {
        let mut sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let Some(session) = sessions.get_mut(&handle.id) else {
            return Ok(false);
        };
        if session.scope != *scope || session.revision != handle.revision {
            return Err(TerminalError::InvalidScope);
        }
        if !session.output.is_exited() {
            return Ok(false);
        }
        session.process.terminate()?;
        session.output.stop();
        sessions.remove(&handle.id);
        Ok(true)
    }

    /// Terminates a single session identified by `(scope, handle)` without
    /// consulting a live project authority, used to reap an in-flight spawn whose
    /// tab was closed or whose project was removed before attachment.
    pub fn terminate_session(
        &self,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<(), TerminalError> {
        let mut sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let Some(session) = sessions.get_mut(&handle.id) else {
            return Ok(());
        };
        if session.scope != *scope || session.revision != handle.revision {
            return Err(TerminalError::InvalidScope);
        }
        session.process.terminate()?;
        session.output.stop();
        sessions.remove(&handle.id);
        Ok(())
    }

    pub fn shutdown(&self) -> Result<(), TerminalError> {
        // Before the table is locked: a create that inserts after this sees
        // the new count and ends its own shell.
        self.shutdowns.fetch_add(1, Ordering::SeqCst);
        self.terminate_where(|_| true).map(|_| ())
    }

    fn terminate_where(
        &self,
        predicate: impl Fn(&Session) -> bool,
    ) -> Result<usize, TerminalError> {
        let mut sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let ids: Vec<_> = sessions
            .iter()
            .filter(|(_, s)| predicate(s))
            .map(|(id, _)| *id)
            .collect();
        let (mut ended, mut failed) = (0, false);
        for id in ids {
            if let Some(session) = sessions.get_mut(&id) {
                if session.process.terminate().is_ok() {
                    session.output.stop();
                    sessions.remove(&id);
                    ended += 1;
                } else {
                    failed = true;
                }
            }
        }
        if failed {
            Err(TerminalError::Backend)
        } else {
            Ok(ended)
        }
    }
}
