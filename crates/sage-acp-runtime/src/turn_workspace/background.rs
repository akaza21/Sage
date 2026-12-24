use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

type CaptureKey = (String, String);
type CaptureEntry = (u64, Arc<AtomicBool>, Option<tokio::task::AbortHandle>);
type CaptureMap = Mutex<HashMap<CaptureKey, CaptureEntry>>;

fn background_captures() -> &'static CaptureMap {
    static CAPTURES: OnceLock<CaptureMap> = OnceLock::new();
    CAPTURES.get_or_init(Mutex::default)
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
