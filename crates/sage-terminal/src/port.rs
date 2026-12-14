use std::{
    collections::HashMap,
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
    stream::spawn_push_stream,
    types::{
        CreatedTerminal, INPUT_BYTES, MAX_GLOBAL, MAX_PER_CHAT, MAX_PER_PROJECT, TerminalError,
        TerminalEventSink, TerminalHandle, TerminalOutputPage, TerminalRevision, TerminalScope,
        TerminalSessionId, validate_dimensions,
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

    fn admits(&self, scope: &TerminalScope) -> Result<bool, TerminalError> {
        let sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let (project, chat) = sessions.values().fold((0, 0), |(project, chat), session| {
            let same_project = session.scope.project == scope.project;
            let same_chat = scope.chat.is_some() && session.scope == *scope;
            (
                project + usize::from(same_project),
                chat + usize::from(same_chat),
            )
        });
        Ok(sessions.len() < MAX_GLOBAL
            && project < MAX_PER_PROJECT
            && (scope.chat.is_none() || chat < MAX_PER_CHAT))
    }

    pub async fn create(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        columns: u16,
        rows: u16,
        event_sink: Option<Arc<dyn TerminalEventSink>>,
    ) -> Result<CreatedTerminal, TerminalError> {
        self.create_with_shell(authority, scope, columns, rows, event_sink, None)
            .await
    }

    pub async fn create_with_shell(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        columns: u16,
        rows: u16,
        event_sink: Option<Arc<dyn TerminalEventSink>>,
        shell_override: Option<&str>,
    ) -> Result<CreatedTerminal, TerminalError> {
        validate_dimensions(columns, rows)?;
        let (_lease, root) = authority.resolve_launch_root(scope).await?;
        if !self.admits(scope)? {
            return Err(TerminalError::Capacity);
        }
        // Spawning a shell can take a while (ConPTY on Windows), so the
        // session table stays unlocked for reads, writes and resizes of the
        // other terminals meanwhile. `_lease` holds the project transition
        // lock. Shutdown does not take that lock, so a shutdown during the
        // spawn is caught below by its counter.
        let shutdowns = self.shutdowns.load(Ordering::SeqCst);
        root.revalidate().map_err(|_| TerminalError::InvalidScope)?;
        let output = TerminalOutputBuffer::new();
        let (mut process, mut cleanup_unknown) = match self.factory.spawn_with_shell(
            &root,
            columns,
            rows,
            output.clone(),
            shell_override,
        ) {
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
        let push_output = output.clone();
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
        if let Some(sink) = event_sink {
            spawn_push_stream(handle, push_output, sink);
        }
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

    pub async fn close(
        &self,
        authority: &dyn TerminalAuthority,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<(), TerminalError> {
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
        session.process.terminate()?;
        session.output.stop();
        sessions.remove(&handle.id);
        Ok(())
    }

    pub fn close_chat(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> Result<(), TerminalError> {
        self.terminate_matching(|scope| {
            &scope.project == project && scope.chat.as_ref() == Some(chat)
        })
    }

    pub fn project_changed(
        &self,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        self.terminate_matching(|scope| &scope.project != project || scope.generation != generation)
    }

    /// Terminates all sessions belonging to `project`, leaving terminals owned by
    /// other live projects untouched.
    pub fn close_project(&self, project: &SageProjectId) -> Result<(), TerminalError> {
        self.terminate_matching(|scope| &scope.project == project)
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
        self.terminate_matching(|_| true)
    }

    fn terminate_matching(
        &self,
        predicate: impl Fn(&TerminalScope) -> bool,
    ) -> Result<(), TerminalError> {
        let mut sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let ids = sessions
            .iter()
            .filter(|(_, session)| predicate(&session.scope))
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        let mut failed = false;
        for id in ids {
            if let Some(session) = sessions.get_mut(&id) {
                if session.process.terminate().is_ok() {
                    session.output.stop();
                    sessions.remove(&id);
                } else {
                    failed = true;
                }
            }
        }
        if failed {
            Err(TerminalError::Backend)
        } else {
            Ok(())
        }
    }
}
