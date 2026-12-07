use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use sage_acp_store::store::workspace_settle::MAX_ACTIVE_BASELINES;
use sage_db::database::Database;

use super::BaselineCapture;

type CaptureKey = (String, String);
type CaptureEntry = (u64, Arc<AtomicBool>, Option<tokio::task::AbortHandle>);
type CaptureMap = Mutex<HashMap<CaptureKey, CaptureEntry>>;

struct CaptureGuard(CaptureKey, u64);

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let mut map = background_captures()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.get(&self.0).is_some_and(|entry| entry.0 == self.1) {
            map.remove(&self.0);
        }
    }
}

fn background_captures() -> &'static CaptureMap {
    static CAPTURES: OnceLock<CaptureMap> = OnceLock::new();
    CAPTURES.get_or_init(Mutex::default)
}

pub fn is_background_capture_active(session: &str, key: &str) -> bool {
    background_captures()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(&(session.to_owned(), key.to_owned()))
}

pub fn cancel_background_capture(session: &str, key: &str) {
    let removed = background_captures()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(session.to_owned(), key.to_owned()));
    if let Some((_, cancelled, abort)) = removed {
        cancelled.store(true, Ordering::Release);
        if let Some(abort) = abort {
            abort.abort();
        }
    }
}

pub fn publish_captured_baseline(
    database: &Database,
    session: &str,
    key: &str,
    captured: BaselineCapture,
) {
    let conn = database.connection();
    let result = match captured {
        BaselineCapture::Captured(mark) => {
            super::publish_baseline(&conn, session, key, Some(*mark))
        }
        BaselineCapture::Unsupported => super::publish_baseline(&conn, session, key, None),
        BaselineCapture::Failed => super::publish_baseline_failure(&conn, session, key),
    };
    drop(conn);
    if let Err(error) = result {
        tracing::warn!(?error, "Workspace baseline was not saved");
        let _ = super::forget_unprepared(&database.connection(), session, key);
    }
}

pub fn spawn_background_capture<F>(database: &Database, session: &str, key: &str, capture: F)
where
    F: Future<Output = BaselineCapture> + Send + 'static,
{
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        publish_captured_baseline(database, session, key, BaselineCapture::Failed);
        return;
    };
    let map_key = (session.to_owned(), key.to_owned());
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let cancelled = Arc::new(AtomicBool::new(false));
    let previous = {
        let mut map = background_captures()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !map.contains_key(&map_key) && map.len() >= MAX_ACTIVE_BASELINES as usize {
            drop(map);
            publish_captured_baseline(database, session, key, BaselineCapture::Failed);
            return;
        }
        map.insert(map_key.clone(), (id, cancelled.clone(), None))
    };
    if let Some((_, prev_cancel, prev_abort)) = previous {
        prev_cancel.store(true, Ordering::Release);
        if let Some(prev_abort) = prev_abort {
            prev_abort.abort();
        }
    }
    let guard = CaptureGuard(map_key.clone(), id);
    let (task_cancelled, db, task_key) = (cancelled.clone(), database.clone(), map_key.clone());
    let handle = runtime.spawn(async move {
        let _guard = guard;
        {
            let db = db;
            let captured = capture.await;
            if !task_cancelled.load(Ordering::Acquire) {
                publish_captured_baseline(&db, &task_key.0, &task_key.1, captured);
            }
        }
    });
    let mut map = background_captures()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(entry) = map.get_mut(&map_key)
        && entry.0 == id
    {
        entry.2 = Some(handle.abort_handle());
    } else if cancelled.load(Ordering::Acquire) {
        drop(map);
        handle.abort();
    }
}
