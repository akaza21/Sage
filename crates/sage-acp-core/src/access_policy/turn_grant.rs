use sage_acp_protocol::access_mode::SessionAccessMode;

use super::session_mode;

type TurnAccessKey = (usize, String, String);

#[derive(Clone)]
struct TurnAccessEntry {
    mode: SessionAccessMode,
    binding_id: String,
    choice: ModeChoice,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeChoice {
    Delivered,
    BeingSent,
    SinceMessage,
}

/// Bounded per-chat registry of `(SessionAccessMode, binding_id)` grants
/// used by hosts to authorize harness-started follow-up turns (e.g. background subagents).
#[derive(Default)]
pub struct HarnessTurnAccessRegistry {
    grants: std::sync::Mutex<std::collections::HashMap<TurnAccessKey, TurnAccessEntry>>,
}

impl HarnessTurnAccessRegistry {
    const CAP: usize = 256;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
        binding_id: &str,
        mode: SessionAccessMode,
    ) {
        let key = (runtime_key, project_id.to_owned(), chat_id.to_owned());
        let mut map = self
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let undelivered = map
            .get(&key)
            .is_some_and(|entry| entry.choice != ModeChoice::Delivered);
        let entry = TurnAccessEntry {
            mode,
            binding_id: binding_id.to_owned(),
            choice: if undelivered {
                ModeChoice::BeingSent
            } else {
                ModeChoice::Delivered
            },
        };
        if !map.contains_key(&key)
            && map.len() >= Self::CAP
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        map.insert(key, entry);
    }

    pub fn message_delivered(&self, runtime_key: usize, project_id: &str, chat_id: &str) {
        let mut map = self
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = map.get_mut(&(runtime_key, project_id.to_owned(), chat_id.to_owned()))
            && entry.choice == ModeChoice::BeingSent
        {
            entry.choice = ModeChoice::Delivered;
        }
    }

    /// Updates a chat's active access mode immediately (e.g. when the user lowers
    /// Full access -> Read-only while background subagents are still running),
    /// preserving any previously recorded `binding_id` when `binding_id` is `None`.
    pub fn update_mode(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
    ) {
        let key = (runtime_key, project_id.to_owned(), chat_id.to_owned());
        let mut map = self
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let preserved = binding_id
            .map(str::to_owned)
            .or_else(|| map.get(&key).map(|entry| entry.binding_id.clone()))
            .unwrap_or_default();
        if !map.contains_key(&key)
            && map.len() >= Self::CAP
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        map.insert(
            key,
            TurnAccessEntry {
                mode,
                binding_id: preserved,
                choice: ModeChoice::SinceMessage,
            },
        );
    }

    pub fn lookup(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
    ) -> Option<(SessionAccessMode, Option<&'static str>)> {
        let map = self
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&(runtime_key, project_id.to_owned(), chat_id.to_owned()))
            .map(|entry| (entry.mode, session_mode(&entry.binding_id, entry.mode)))
    }

    pub fn chosen_since_message(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
    ) -> bool {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(runtime_key, project_id.to_owned(), chat_id.to_owned()))
            .is_none_or(|entry| entry.choice != ModeChoice::Delivered)
    }

    pub fn lookup_binding(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
    ) -> Option<String> {
        let map = self
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&(runtime_key, project_id.to_owned(), chat_id.to_owned()))
            .map(|entry| entry.binding_id.clone())
            .filter(|id| !id.is_empty())
    }
}
