use std::{
    collections::HashSet,
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

static WINDOW_MINIMIZED: AtomicBool = AtomicBool::new(false);
static SHOWN_CHATS: OnceLock<RwLock<Option<HashSet<String>>>> = OnceLock::new();

fn shown_slot() -> &'static RwLock<Option<HashSet<String>>> {
    SHOWN_CHATS.get_or_init(|| RwLock::new(None))
}

pub fn set_window_minimized(minimized: bool) {
    WINDOW_MINIMIZED.store(minimized, Ordering::Release);
}

pub fn is_window_minimized() -> bool {
    WINDOW_MINIMIZED.load(Ordering::Acquire)
}

pub fn set_shown_chat_ids(ids: impl IntoIterator<Item = String>) {
    let next: HashSet<String> = ids.into_iter().collect();
    if let Ok(mut guard) = shown_slot().write() {
        *guard = Some(next);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_minimized_chats_report_not_visible() {
        set_window_minimized(false);
        set_shown_chat_ids(["chat-visible".to_owned()]);
        assert!(is_chat_visible("chat-visible"));
        assert!(!is_chat_visible("chat-background"));

        set_window_minimized(true);
        assert!(!is_chat_visible("chat-visible"));

        set_window_minimized(false);
        if let Ok(mut guard) = shown_slot().write() {
            *guard = None;
        }
        assert!(is_chat_visible("chat-background"));
    }
}
