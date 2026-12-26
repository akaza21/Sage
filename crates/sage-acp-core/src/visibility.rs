use std::{
    collections::{HashMap, HashSet},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_TRACKED_CLIENTS: usize = 64;

static WINDOW_MINIMIZED: AtomicBool = AtomicBool::new(false);
static CLIENT_PRESENCE_TRACKED: AtomicBool = AtomicBool::new(false);
static HAS_ACTIVE_CLIENTS: AtomicBool = AtomicBool::new(false);
static SHOWN_CHATS: OnceLock<RwLock<Option<HashSet<String>>>> = OnceLock::new();
static CLIENT_SHOWN_CHATS: OnceLock<RwLock<HashMap<String, HashSet<String>>>> = OnceLock::new();

fn shown_slot() -> &'static RwLock<Option<HashSet<String>>> {
    SHOWN_CHATS.get_or_init(|| RwLock::new(None))
}

fn client_shown_slot() -> &'static RwLock<HashMap<String, HashSet<String>>> {
    CLIENT_SHOWN_CHATS.get_or_init(|| RwLock::new(HashMap::new()))
}

pub fn set_window_minimized(minimized: bool) {
    WINDOW_MINIMIZED.store(minimized, Ordering::Release);
}

pub fn set_headless_mode(headless: bool) {
    CLIENT_PRESENCE_TRACKED.store(headless, Ordering::Release);
    if !headless {
        HAS_ACTIVE_CLIENTS.store(false, Ordering::Release);
        if let Ok(mut clients) = client_shown_slot().write() {
            clients.clear();
        }
    }
}

pub fn set_has_active_clients(active: bool) {
    CLIENT_PRESENCE_TRACKED.store(true, Ordering::Release);
    HAS_ACTIVE_CLIENTS.store(active, Ordering::Release);
}

pub fn has_active_clients() -> bool {
    if !CLIENT_PRESENCE_TRACKED.load(Ordering::Acquire) {
        return !WINDOW_MINIMIZED.load(Ordering::Acquire);
    }
    HAS_ACTIVE_CLIENTS.load(Ordering::Acquire)
}

pub fn is_window_minimized() -> bool {
    if WINDOW_MINIMIZED.load(Ordering::Acquire) {
        return true;
    }
    CLIENT_PRESENCE_TRACKED.load(Ordering::Acquire) && !HAS_ACTIVE_CLIENTS.load(Ordering::Acquire)
}

pub fn set_shown_chat_ids(ids: impl IntoIterator<Item = String>) {
    let next: HashSet<String> = ids.into_iter().collect();
    if let Ok(mut guard) = shown_slot().write() {
        *guard = Some(next);
    }
}

pub fn set_client_shown_chat_ids(client_id: &str, ids: impl IntoIterator<Item = String>) {
    let next: HashSet<String> = ids.into_iter().collect();
    if let Ok(mut clients) = client_shown_slot().write() {
        if clients.len() >= MAX_TRACKED_CLIENTS && !clients.contains_key(client_id) {
            return;
        }
        clients.insert(client_id.to_owned(), next);
        let union: HashSet<String> = clients
            .values()
            .flat_map(|set| set.iter().cloned())
            .collect();
        if let Ok(mut guard) = shown_slot().write() {
            *guard = Some(union);
        }
    }
}

pub fn remove_client_shown_chats(client_id: &str) {
    if let Ok(mut clients) = client_shown_slot().write() {
        clients.remove(client_id);
        let union: HashSet<String> = clients
            .values()
            .flat_map(|set| set.iter().cloned())
            .collect();
        if let Ok(mut guard) = shown_slot().write() {
            *guard = if clients.is_empty() {
                None
            } else {
                Some(union)
            };
        }
    }
}

pub fn is_chat_visible(chat_id: &str) -> bool {
    if is_window_minimized() {
        return false;
    }
    match shown_slot().read() {
        Ok(guard) => match guard.as_ref() {
            Some(shown) => shown.contains(chat_id),
            None => true,
        },
        Err(_) => true,
    }
}
