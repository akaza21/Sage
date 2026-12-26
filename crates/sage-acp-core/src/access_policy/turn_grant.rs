use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::sync::lock;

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

    fn read<R>(
        &self,
        (runtime_key, project_id, chat_id): (usize, &str, &str),
        read: impl FnOnce(&mut TurnAccessEntry) -> R,
    ) -> Option<R> {
        let key = (runtime_key, project_id.to_owned(), chat_id.to_owned());
        lock(&self.grants).get_mut(&key).map(read)
    }

    fn store(
        &self,
        (runtime_key, project_id, chat_id): (usize, &str, &str),
        entry: impl FnOnce(Option<&TurnAccessEntry>) -> TurnAccessEntry,
    ) {
        let key = (runtime_key, project_id.to_owned(), chat_id.to_owned());
        let mut map = lock(&self.grants);
        let entry = entry(map.get(&key));
        if !map.contains_key(&key)
            && map.len() >= Self::CAP
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        map.insert(key, entry);
    }

    pub fn record(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
        binding_id: &str,
        mode: SessionAccessMode,
    ) {
        self.store((runtime_key, project_id, chat_id), |previous| {
            let undelivered = previous.is_some_and(|entry| entry.choice != ModeChoice::Delivered);
            TurnAccessEntry {
                mode,
                binding_id: binding_id.to_owned(),
                choice: if undelivered {
                    ModeChoice::BeingSent
                } else {
                    ModeChoice::Delivered
                },
            }
        });
    }

    pub fn message_delivered(&self, runtime_key: usize, project_id: &str, chat_id: &str) {
        self.read((runtime_key, project_id, chat_id), |entry| {
            if entry.choice == ModeChoice::BeingSent {
                entry.choice = ModeChoice::Delivered;
            }
        });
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
        self.store((runtime_key, project_id, chat_id), |previous| {
            let recorded = previous.map(|entry| entry.binding_id.as_str());
            TurnAccessEntry {
                mode,
                binding_id: binding_id.or(recorded).unwrap_or_default().to_owned(),
                choice: ModeChoice::SinceMessage,
            }
        });
    }

    pub fn lookup(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
    ) -> Option<(SessionAccessMode, Option<&'static str>)> {
        self.read((runtime_key, project_id, chat_id), |entry| {
            (entry.mode, session_mode(&entry.binding_id, entry.mode))
        })
    }

    pub fn chosen_since_message(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
    ) -> bool {
        self.read((runtime_key, project_id, chat_id), |entry| {
            entry.choice != ModeChoice::Delivered
        })
        .unwrap_or(true)
    }

    pub fn lookup_binding(
        &self,
        runtime_key: usize,
        project_id: &str,
        chat_id: &str,
    ) -> Option<String> {
        self.read((runtime_key, project_id, chat_id), |entry| {
            entry.binding_id.clone()
        })
        .filter(|id| !id.is_empty())
    }
}
