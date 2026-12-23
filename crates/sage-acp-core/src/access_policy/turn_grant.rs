use sage_acp_protocol::access_mode::SessionAccessMode;

use super::session_mode;

type TurnAccessKey = (usize, String, String);

#[derive(Clone)]
struct TurnAccessEntry {
    mode: SessionAccessMode,
    binding_id: String,
    chosen_since_message: bool,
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
        let entry = TurnAccessEntry {
            mode,
            binding_id: binding_id.to_owned(),
            chosen_since_message: false,
        };
        let mut map = self
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !map.contains_key(&key)
            && map.len() >= Self::CAP
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        map.insert(key, entry);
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
                chosen_since_message: true,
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
            .is_none_or(|entry| entry.chosen_since_message)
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
