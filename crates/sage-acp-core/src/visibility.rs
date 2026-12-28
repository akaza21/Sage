use std::{
    collections::{HashMap, HashSet},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_TRACKED_CLIENTS: usize = 64;

static WINDOW_MINIMIZED: AtomicBool = AtomicBool::new(false);
static IS_HEADLESS: AtomicBool = AtomicBool::new(false);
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
    IS_HEADLESS.store(headless, Ordering::Release);
    if !headless {
        HAS_ACTIVE_CLIENTS.store(false, Ordering::Release);
        if let Ok(mut clients) = client_shown_slot().write() {
            clients.clear();
        }
    }
}

pub fn set_has_active_clients(active: bool) {
    HAS_ACTIVE_CLIENTS.store(active, Ordering::Release);
}

/// Whether nobody looks: neither the window of the app nor a connected client.
pub fn is_window_minimized() -> bool {
    !is_app_in_front() && !HAS_ACTIVE_CLIENTS.load(Ordering::Acquire)
}

pub fn is_app_in_front() -> bool {
    !IS_HEADLESS.load(Ordering::Acquire) && !WINDOW_MINIMIZED.load(Ordering::Acquire)
}

pub fn set_shown_chat_ids(ids: impl IntoIterator<Item = String>) {
    let next: HashSet<String> = ids.into_iter().collect();
    if let Ok(mut guard) = shown_slot().write() {
        *guard = Some(next);
    }
}

pub fn set_client_shown_chat_ids(client_id: &str, ids: impl IntoIterator<Item = String>) {
    if let Ok(mut clients) = client_shown_slot().write()
        && (clients.len() < MAX_TRACKED_CLIENTS || clients.contains_key(client_id))
    {
        clients.insert(client_id.to_owned(), ids.into_iter().collect());
    }
}

pub fn remove_client_shown_chats(client_id: &str) {
    if let Ok(mut clients) = client_shown_slot().write() {
        clients.remove(client_id);
    }
}

/// Whether the window of the app or a connected client shows the chat.
pub fn is_chat_visible(chat_id: &str) -> bool {
    if is_window_minimized() {
        return false;
    }
    let clients = client_shown_slot().read();
    let shown_there = clients.is_ok_and(|clients| {
        let is_unknown = IS_HEADLESS.load(Ordering::Acquire) && clients.is_empty();
        is_unknown || clients.values().any(|shown| shown.contains(chat_id))
    });
    shown_there || (is_app_in_front() && is_in_window(chat_id))
}

fn is_in_window(chat_id: &str) -> bool {
    match shown_slot().read() {
        Ok(shown) => (shown.as_ref()).is_none_or(|shown| shown.contains(chat_id)),
        Err(_) => true,
    }
}
