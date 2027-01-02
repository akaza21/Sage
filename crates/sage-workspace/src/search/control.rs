//! Cancellation, wakeups, and live progress for one workspace search (`#1407`),
//! shared between callers (UI / remote RPC) and parallel search workers.

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

use sage_core::sync::lock;

#[derive(Default)]
struct CancelHooks {
    next_id: u64,
    callbacks: Vec<(u64, Box<dyn Fn() + Send>)>,
    wakers: Vec<(u64, Waker)>,
}

#[derive(Default)]
struct SearchControlInner {
    cancelled: AtomicBool,
    matches_found: AtomicUsize,
    files_opened: AtomicUsize,
    bytes_read: AtomicU64,
    hooks: Mutex<CancelHooks>,
}

/// Cheap clonable handle: callers cancel superseded searches, await cancellation
/// without polling, and observe live match/file/byte progress.
#[derive(Clone, Default)]
pub struct SearchControl(Arc<SearchControlInner>);

impl fmt::Debug for SearchControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchControl")
            .field("cancelled", &self.is_cancelled())
            .field("matches_found", &self.matches_found())
            .field("files_opened", &self.files_opened())
            .field("bytes_read", &self.bytes_read())
            .finish()
    }
}

/// Unregisters a cancellation callback when the owning worker pool shuts down.
pub(super) struct CancelHookGuard {
    control: SearchControl,
    id: Option<u64>,
}

impl Drop for CancelHookGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            lock(&self.control.0.hooks)
                .callbacks
                .retain(|(entry_id, _)| *entry_id != id);
        }
    }
}

/// Pure-`std` future that resolves as soon as [`SearchControl::cancel`] is called.
pub struct SearchCancelledFuture {
    control: SearchControl,
    waker_id: Option<u64>,
}

impl Future for SearchCancelledFuture {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.control.is_cancelled() {
            return Poll::Ready(());
        }
        let mut hooks = lock(&self.control.0.hooks);
        if self.control.is_cancelled() {
            return Poll::Ready(());
        }
        if let Some(id) = self.waker_id
            && let Some((_, existing)) = hooks
                .wakers
                .iter_mut()
                .find(|(entry_id, _)| *entry_id == id)
        {
            existing.clone_from(cx.waker());
            return Poll::Pending;
        }
        hooks.next_id = hooks.next_id.wrapping_add(1);
        let id = hooks.next_id;
        hooks.wakers.push((id, cx.waker().clone()));
        drop(hooks);
        self.waker_id = Some(id);
        Poll::Pending
    }
}

impl Drop for SearchCancelledFuture {
    fn drop(&mut self) {
        if let Some(id) = self.waker_id.take() {
            lock(&self.control.0.hooks)
                .wakers
                .retain(|(entry_id, _)| *entry_id != id);
        }
    }
}

impl SearchControl {
    /// Cancels the search immediately, waking sleeping worker pools and async waiters.
    pub fn cancel(&self) {
        if self.0.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let (callbacks, wakers) = {
            let mut hooks = lock(&self.0.hooks);
            (
                std::mem::take(&mut hooks.callbacks),
                std::mem::take(&mut hooks.wakers),
            )
        };
        for (_, callback) in callbacks {
            callback();
        }
        for (_, waker) in wakers {
            waker.wake();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    /// Returns a future that resolves immediately when this search is cancelled.
    pub fn cancelled(&self) -> SearchCancelledFuture {
        SearchCancelledFuture {
            control: self.clone(),
            waker_id: None,
        }
    }

    /// Matches found so far, capped by the engine's result limit.
    pub fn matches_found(&self) -> usize {
        self.0.matches_found.load(Ordering::Relaxed)
    }

    /// Total files opened by workers during this search.
    pub fn files_opened(&self) -> usize {
        self.0.files_opened.load(Ordering::Relaxed)
    }

    /// Total file body bytes read by workers during this search.
    pub fn bytes_read(&self) -> u64 {
        self.0.bytes_read.load(Ordering::Relaxed)
    }

    pub(super) fn note_matches(&self, count: usize) {
        self.0.matches_found.store(count, Ordering::Relaxed);
    }

    pub(super) fn note_file_opened(&self) {
        self.0.files_opened.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn note_bytes_read(&self, bytes: u64) {
        self.0.bytes_read.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(super) fn on_cancel(&self, callback: impl Fn() + Send + 'static) -> CancelHookGuard {
        let mut hooks = lock(&self.0.hooks);
        if self.is_cancelled() {
            drop(hooks);
            callback();
            return CancelHookGuard {
                control: self.clone(),
                id: None,
            };
        }
        hooks.next_id = hooks.next_id.wrapping_add(1);
        let id = hooks.next_id;
        hooks.callbacks.push((id, Box::new(callback)));
        CancelHookGuard {
            control: self.clone(),
            id: Some(id),
        }
    }
}
