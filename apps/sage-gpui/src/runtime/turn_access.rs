//! Live access-mode resolution and synchronization for harness-started follow-up turns.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use sage_acp_core::{HarnessTurnAccessRegistry, plans_in_read_only, session_mode};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::error::AppResult;

use super::model_discovery::SendPromptRequest;
use super::{BackendRuntime, RuntimeInner};

const MAX_TRACKED_ACCESS_ORDERS: usize = 256;
static NEXT_ACCESS_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Default)]
struct AccessOrderEntry {
    latest_seq: u64,
    persisted_seq: u64,
}

type AccessOrderKey = (usize, String, String);

fn grants() -> &'static HarnessTurnAccessRegistry {
    static GRANTS: OnceLock<HarnessTurnAccessRegistry> = OnceLock::new();
    GRANTS.get_or_init(HarnessTurnAccessRegistry::new)
}

fn access_orders() -> &'static Mutex<HashMap<AccessOrderKey, AccessOrderEntry>> {
    static ORDERS: OnceLock<Mutex<HashMap<AccessOrderKey, AccessOrderEntry>>> = OnceLock::new();
    ORDERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn access_persist_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn has_pending_access_write(key: usize, project_id: &str, chat_id: &str) -> bool {
    let guard = access_orders()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .get(&(key, project_id.to_owned(), chat_id.to_owned()))
        .is_some_and(|entry| entry.latest_seq > entry.persisted_seq)
}

pub(super) fn install_harness_turn_access(inner: &Arc<RuntimeInner>) {
    let weak = Arc::downgrade(inner);
    inner.acp.set_harness_turn_access(Arc::new(move |owner| {
        let rt = weak.upgrade()?;
        let (access, native) = resolve_live_harness_turn_access(&rt, owner)?;
        let key = Arc::as_ptr(&rt) as usize;
        let chosen =
            grants().chosen_since_message(key, owner.project_id.as_str(), owner.chat_id.as_str());
        Some((access, native, chosen))
    }));
}

pub(super) fn record_turn_access(rt: &BackendRuntime, req: &SendPromptRequest, binding_id: &str) {
    let key = Arc::as_ptr(&rt.inner) as usize;
    grants().record(
        key,
        &req.project_id,
        &req.chat_id,
        binding_id,
        req.access_mode,
    );
    install_harness_turn_access(&rt.inner);
}

pub(super) fn record_delivery(rt: &BackendRuntime, req: &SendPromptRequest) {
    let key = Arc::as_ptr(&rt.inner) as usize;
    grants().message_delivered(key, &req.project_id, &req.chat_id);
}

pub(super) fn keep_chat_access_choice(
    rt: &BackendRuntime,
    owner: &RuntimeOwner,
    binding_id: &str,
    sent: SessionAccessMode,
) {
    let _persist_guard = access_persist_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let chat_id = owner.chat_id.as_str();
    let kept = saved_access(&rt.inner, owner.project_id.as_str(), chat_id).and_then(|saved| {
        let only_planning = sent == SessionAccessMode::Plan && plans_in_read_only(binding_id);
        let Some(mode) = saved.or((!only_planning).then_some(sent)) else {
            return Ok(false);
        };
        persist_session_access(&rt.inner.settings, owner.session_id.as_str(), mode)?;
        rt.inner.settings.clear_chat_draft_access(chat_id)
    });
    if let Err(error) = kept {
        tracing::warn!(?error, "access mode of the chat was not kept");
    }
}

fn saved_access(
    inner: &RuntimeInner,
    project_id: &str,
    chat_id: &str,
) -> AppResult<Option<SessionAccessMode>> {
    let session = sage_acp_store::current_or_last_session(&inner.database, project_id, chat_id)
        .map_err(super::session_lifecycle::invalid_request)?;
    inner.settings.newest_chat_access(
        chat_id,
        session.as_ref().map_or(&[], |s| &s.chat_session_ids),
    )
}

fn live_access(
    inner: &RuntimeInner,
    key: usize,
    project_id: &str,
    chat_id: &str,
) -> Option<SessionAccessMode> {
    let granted = grants()
        .lookup(key, project_id, chat_id)
        .map(|(mode, _)| mode);
    let saved = saved_access(inner, project_id, chat_id).ok().flatten();
    if has_pending_access_write(key, project_id, chat_id) {
        return granted.or(saved);
    }
    granted
        .into_iter()
        .chain(saved)
        .min_by_key(|mode| sage_acp_service::access_rank(*mode))
}

pub(super) fn resolve_live_harness_turn_access(
    inner: &Arc<RuntimeInner>,
    owner: &RuntimeOwner,
) -> Option<(SessionAccessMode, Option<&'static str>)> {
    let key = Arc::as_ptr(inner) as usize;
    let project_id = owner.project_id.as_str();
    let chat_id = owner.chat_id.as_str();
    let effective_mode = live_access(inner, key, project_id, chat_id)?;

    let binding_id = grants()
        .lookup_binding(key, project_id, chat_id)
        .or_else(|| {
            let draft = inner.settings.chat_draft_access(chat_id).ok().flatten();
            draft.map(|d| d.binding_id)
        })
        .or_else(|| {
            sage_acp_store::session_chat_and_binding(&inner.database, &owner.session_id)
                .ok()
                .flatten()
                .map(|(_, binding)| binding)
        });
    let native_mode = binding_id
        .as_deref()
        .and_then(|binding| session_mode(binding, effective_mode));
    Some((effective_mode, native_mode))
}

/// Resolves a binding-admitted `SessionAccessMode` for a delegated child turn or parent wake.
/// Preserves the parent's persisted/live mode when `requested` is `None` (wake turns), and maps
/// `ReadOnly` / `WorkspaceWrite` onto the binding's closest safe native mode when the binding has
/// an explicit native access-mode table (never escalating to `FullAccess`).
pub(super) fn resolve_delegated_turn_access_mode(
    rt: &BackendRuntime,
    project_id: &str,
    chat_id: &str,
    binding_id: &str,
    requested: Option<SessionAccessMode>,
) -> AppResult<SessionAccessMode> {
    let base = match requested {
        Some(mode) if !sage_acp_core::child_can_use(binding_id, mode) => {
            return Err(sage_core::error::AppError::InvalidRequest(
                "A Codex child agent can't use this access mode.".into(),
            ));
        }
        Some(mode) => mode,
        None => live_access(
            &rt.inner,
            Arc::as_ptr(&rt.inner) as usize,
            project_id,
            chat_id,
        )
        .unwrap_or(SessionAccessMode::ReadOnly),
    };
    let native_modes = sage_acp_core::native_access_modes(binding_id);
    if base == SessionAccessMode::Plan && native_modes.is_empty() && !plans_in_read_only(binding_id)
    {
        return Ok(SessionAccessMode::ReadOnly);
    }
    if native_modes.is_empty() || native_modes.iter().any(|m| m.id == base) {
        return Ok(base);
    }
    let candidates: &[SessionAccessMode] = match base {
        SessionAccessMode::ReadOnly => &[SessionAccessMode::Plan, SessionAccessMode::Ask],
        SessionAccessMode::WorkspaceWrite => {
            &[SessionAccessMode::AcceptEdits, SessionAccessMode::Ask]
        }
        SessionAccessMode::AcceptEdits => &[SessionAccessMode::Ask, SessionAccessMode::Plan],
        SessionAccessMode::Auto => &[SessionAccessMode::AcceptEdits, SessionAccessMode::Ask],
        _ => &[SessionAccessMode::Ask, SessionAccessMode::Plan],
    };
    Ok(candidates
        .iter()
        .copied()
        .find(|cand| native_modes.iter().any(|m| m.id == *cand))
        .unwrap_or(SessionAccessMode::Ask))
}

impl BackendRuntime {
    pub(crate) fn saved_access_mode(
        &self,
        project_id: &str,
        chat_id: &str,
        binding: &str,
    ) -> Option<SessionAccessMode> {
        saved_access(&self.inner, project_id, chat_id)
            .ok()
            .flatten()
            .map(|saved| sage_acp_core::usable_saved_mode(binding, saved))
    }

    pub fn turn_access(
        &self,
        session_id: &str,
        turn_id: &str,
    ) -> AppResult<Option<SessionAccessMode>> {
        let intent =
            sage_acp_store::turn_client_intent_id(&self.inner.database, session_id, turn_id)
                .map_err(super::session_lifecycle::invalid_request)?;
        intent.map_or(Ok(None), |intent| self.inner.settings.turn_access(&intent))
    }

    /// Resolves the binding-admitted access mode used by `GpuiChildRunner` for a child or wake turn.
    pub fn resolve_delegated_access_mode(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: &str,
        requested: Option<SessionAccessMode>,
    ) -> AppResult<SessionAccessMode> {
        resolve_delegated_turn_access_mode(self, project_id, chat_id, binding_id, requested)
    }
    /// Atomically assigns the next click-order sequence number and updates the in-memory live
    /// harness-turn access grant immediately on the caller thread (zero I/O).
    pub fn begin_access_mode_update(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
    ) -> u64 {
        let key = Arc::as_ptr(&self.inner) as usize;
        let binding = binding_id.filter(|b| !b.trim().is_empty());
        let mut orders = access_orders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if orders.len() >= MAX_TRACKED_ACCESS_ORDERS {
            orders.retain(|_, entry| entry.latest_seq > entry.persisted_seq);
        }
        let seq = NEXT_ACCESS_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let entry = orders
            .entry((key, project_id.to_owned(), chat_id.to_owned()))
            .or_default();
        entry.latest_seq = seq;
        grants().update_mode(key, project_id, chat_id, binding, mode);
        seq
    }

    /// Serializes SQLite persistence for a prior `begin_access_mode_update` call and drops stale
    /// out-of-order writes so an earlier click can never overwrite a newer grant in SQLite or memory.
    pub fn persist_chat_access_mode_if_current(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
        seq: u64,
    ) -> AppResult<bool> {
        let _persist_guard = access_persist_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = Arc::as_ptr(&self.inner) as usize;
        let order_key = (key, project_id.to_owned(), chat_id.to_owned());
        {
            let orders = access_orders()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if orders
                .get(&order_key)
                .is_none_or(|entry| entry.latest_seq != seq)
            {
                return Ok(false);
            }
        }
        let session =
            sage_acp_store::current_or_last_session(&self.inner.database, project_id, chat_id)
                .map_err(super::session_lifecycle::invalid_request)?;
        if let Some(session) = session {
            persist_session_access(&self.inner.settings, &session.session_id, mode)?;
            self.inner.settings.clear_chat_draft_access(chat_id)?;
        } else if let Some(binding) = binding_id.filter(|b| !b.trim().is_empty()) {
            self.inner.settings.set_chat_draft_access(
                chat_id,
                binding,
                mode,
                sage_core::time::now_millis(),
            )?;
        }
        let mut orders = access_orders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = orders.get_mut(&order_key)
            && entry.latest_seq == seq
        {
            entry.persisted_seq = entry.persisted_seq.max(seq);
        }
        Ok(true)
    }

    /// Synchronously updates the in-memory harness-turn grant and persists it to SQLite.
    pub fn set_chat_access_mode(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
    ) -> AppResult<()> {
        let seq = self.begin_access_mode_update(project_id, chat_id, binding_id, mode);
        let _ =
            self.persist_chat_access_mode_if_current(project_id, chat_id, binding_id, mode, seq)?;
        Ok(())
    }

    /// Resolves the live `(SessionAccessMode, Option<&'static str>)` grant used for a
    /// harness-started follow-up turn on `owner`.
    pub fn resolve_harness_turn_access(
        &self,
        owner: &RuntimeOwner,
    ) -> Option<(SessionAccessMode, Option<&'static str>)> {
        resolve_live_harness_turn_access(&self.inner, owner)
    }
}

fn persist_session_access(
    settings: &sage_workbench_store::SettingsStore,
    session_id: &str,
    mode: SessionAccessMode,
) -> AppResult<()> {
    let now = sage_core::time::now_millis();
    if mode.needs_confirmation() {
        let token = settings.prepare_chat_access(session_id, mode, now)?;
        settings.grant_chat_access(session_id, mode, &token, now)
    } else {
        settings.set_chat_access(session_id, mode, now)
    }
}

pub(super) fn admitted_harnesses_for(
    rt: &BackendRuntime,
) -> Vec<sage_acp_service::AdmittedHarness> {
    rt.harness_definitions()
        .into_iter()
        .filter(|h| h.install_state == "available" && h.binding_id.is_some())
        .map(|h| build_admitted_harness(rt, h))
        .collect()
}

fn build_admitted_harness(
    rt: &BackendRuntime,
    def: sage_domain::harness::HarnessDefinition,
) -> sage_acp_service::AdmittedHarness {
    let binding_id = def.binding_id.unwrap_or_else(|| def.id.clone());
    let mut models = rt.known_models_for_harness(&def.id);
    if models.is_empty()
        && let Ok(remembered) = rt.inner.settings.remembered_harness_models(&def.id)
    {
        models = remembered;
    }
    let default_model_id = models
        .iter()
        .find(|m| m.is_default == Some(true))
        .or_else(|| models.first())
        .map(|m| m.id.clone());
    let (active_turn_steer, images) =
        sage_acp_protocol::intent::BindingId::new("bindingId", &binding_id)
            .ok()
            .and_then(|bid| rt.inner.acp.resolve_session_binding(&bid).ok())
            .and_then(|admitted| admitted.supported_capabilities().ok())
            .map_or((false, false), |caps| {
                (caps.active_turn_steer, caps.prompt_images)
            });
    sage_acp_service::AdmittedHarness {
        harness_id: binding_id,
        brand: def.brand,
        display_name: def.name,
        default_model_id,
        models: models
            .into_iter()
            .map(|m| sage_acp_service::AdmittedModel {
                model_id: m.id,
                display_name: m.name,
                efforts: m.effort_levels.unwrap_or_default(),
                is_default: m.is_default == Some(true),
            })
            .collect(),
        active_turn_steer,
        images,
    }
}
