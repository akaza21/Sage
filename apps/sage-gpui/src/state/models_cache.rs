//! Bounded LRU cache and off-UI-thread async refresh for harness model catalogs,
//! persisted starred models, and thinking effort selection (`0ms` optimistic switching).

use std::collections::HashSet;

use gpui::Context;
use sage_domain::harness::ModelOption;
use sage_host_protocol::id::HostId;

use super::WorkbenchState;
use crate::runtime::BackendRuntime;

const MAX_CACHED_HARNESS_MODELS: usize = 16;
const MAX_STARRED_MODELS: usize = 32;

impl WorkbenchState {
    /// Loads persisted starred models (`harness:model` keys) and remembered per-harness
    /// model catalogs so the picker paints before the first async refresh.
    pub(super) fn load_persisted_models(
        runtime: &BackendRuntime,
    ) -> (HashSet<String>, Vec<(String, Vec<ModelOption>)>) {
        let settings = runtime.settings();
        let starred = settings
            .starred_models()
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(hid, mids)| mids.into_iter().map(move |mid| format!("{hid}:{mid}")))
            .collect();
        let cache = runtime
            .harness_definitions()
            .into_iter()
            .filter_map(|h| {
                let models = settings.remembered_harness_models(&h.id).ok()?;
                (!models.is_empty()).then_some((h.id, models))
            })
            .collect();
        (starred, cache)
    }

    /// O(1) read of cached models for `harness_id` — safe to call inside GPUI `render()`.
    pub fn cached_models_for_harness(&self, harness_id: &str) -> &[ModelOption] {
        self.harness_models_cache
            .iter()
            .rev()
            .find(|(id, _)| id == harness_id)
            .map(|(_, models)| models.as_slice())
            .unwrap_or(&[])
    }

    pub(crate) fn is_fetching_models(&self, harness_id: &str) -> bool {
        let key = (self.active_host_id(), harness_id.to_owned());
        self.models_fetch_tasks.contains_key(&key)
    }

    /// Inserts or promotes `harness_id`'s models in the bounded LRU cache (`limit 16`).
    pub fn cache_harness_models(&mut self, harness_id: String, models: Vec<ModelOption>) {
        if let Some(pos) = self
            .harness_models_cache
            .iter()
            .position(|(id, _)| id == &harness_id)
        {
            self.harness_models_cache.remove(pos);
        }
        if self.harness_models_cache.len() >= MAX_CACHED_HARNESS_MODELS {
            self.harness_models_cache.remove(0);
        }
        self.harness_models_cache.push((harness_id, models));
    }

    /// Applies freshly probed models to the cache and reconciles active/retired model IDs.
    pub(super) fn apply_probed_models_for_harness(
        &mut self,
        harness_id: String,
        models: Vec<ModelOption>,
    ) {
        if models.is_empty() {
            return;
        }
        if self.active_host_id().is_local() {
            self.set_harnesses(self.runtime.harness_definitions());
        }
        self.cache_harness_models(harness_id.clone(), models.clone());
        self.refresh_new_thread_defaults();
        let active_key = self.active_chat_key();
        if self.selected_harness_id.as_deref() == Some(harness_id.as_str()) {
            let launched = ModelOption::launched(&models, self.selected_model_id.as_deref())
                .or_else(|| ModelOption::launched(&models, None))
                .or_else(|| models.first())
                .map(|m| m.id.clone());
            let valid_effort = launched.as_deref().and_then(|mid| {
                let eff = self.selected_effort.as_deref()?;
                models
                    .iter()
                    .find(|m| m.id == mid)
                    .filter(|m| m.lists_effort(eff))
                    .map(|_| eff.to_string())
            });
            self.selected_model_id = launched.clone();
            self.selected_effort = valid_effort.clone();
            if let Some(sel) = self.chat_selections.get_mut(&active_key)
                && sel.harness_id.as_deref() == Some(harness_id.as_str())
            {
                sel.model_id = launched;
                sel.effort = valid_effort;
            }
        }
    }

    /// Canonical model selector for the active chat.
    pub fn select_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let key = self.active_chat_key();
        if let Some(sel) = self.chat_selections.get_mut(&key) {
            sel.effort = self.selected_effort.clone();
        }
        self.select_model_for_chat(&key, model_id, cx);
    }

    /// Refreshes `models_for_harness` off the UI thread; coalesces concurrent calls for the same
    /// harness (`T5`) and always caches non-empty results even if the user switched tabs.
    pub fn request_harness_models_async(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let host_id = self.active_host_id();
        if host_id.is_local() {
            self.runtime
                .engine()
                .set_preferred_harness_id(Some(harness_id.clone()));
        }
        let key = (host_id, harness_id.clone());
        if self.models_fetch_tasks.contains_key(&key)
            || self.models_fetch_tasks.len() >= MAX_CACHED_HARNESS_MODELS
        {
            return;
        }
        let rt = self.runtime.clone();
        let req_id = harness_id;
        let task = cx.spawn(async move |this, cx| {
            let hid = req_id.clone();
            let models = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        let models = rt.models_for_harness(&hid);
                        rt.engine().remember_probed_harness_models(&hid, &models);
                        rt.record_probed_commands(&hid);
                        models
                    })
                    .await
            } else {
                rt.models_for_harness_async_on_host(host_id, &hid).await
            };
            let _ = this.update(cx, |s, cx| {
                s.models_fetch_tasks.remove(&(host_id, req_id.clone()));
                if s.active_host_id() != host_id {
                    if !models.is_empty() {
                        s.keep_background_models(host_id, req_id, models);
                    }
                    return;
                }
                s.draft_commands_rev = s.draft_commands_rev.wrapping_add(1);
                if !models.is_empty() {
                    s.apply_probed_models_for_harness(req_id.clone(), models);
                }
                cx.notify();
            });
        });
        self.models_fetch_tasks.insert(key, task);
    }

    pub(super) fn keep_background_models(
        &mut self,
        host_id: HostId,
        harness_id: String,
        models: Vec<ModelOption>,
    ) {
        let cache = &mut self
            .hosts
            .workspaces
            .entry_mut(host_id)
            .harness_models_cache;
        cache.retain(|(id, _)| id != &harness_id);
        cache.push((harness_id, models));
    }

    /// Schedules an off-UI-thread refresh for the selected harness if its cache entry is empty
    /// and it has not already been probed unsuccessfully in this session (`T5`).
    pub fn ensure_selected_models_cached(&mut self, cx: &mut Context<Self>) {
        if let Some(hid) = self
            .selected_harness()
            .filter(|h| self.cached_models_for_harness(&h.id).is_empty())
            .map(|h| h.id.clone())
        {
            let known = self
                .runtime
                .known_models_for_harness(self.active_host_id(), &hid);
            if !known.is_empty() {
                self.apply_probed_models_for_harness(hid, known);
                cx.notify();
            } else if self
                .models_auto_attempted
                .insert((self.active_host_id(), hid.clone()))
            {
                self.request_harness_models_async(hid, cx);
            }
        }
    }

    pub fn is_model_starred(&self, harness_id: &str, model_id: &str) -> bool {
        self.starred_models
            .contains(&format!("{harness_id}:{model_id}"))
    }

    pub fn toggle_star_model(&mut self, harness_id: &str, model_id: &str, cx: &mut Context<Self>) {
        let key = format!("{harness_id}:{model_id}");
        let starred = if self.starred_models.remove(&key) {
            false
        } else {
            if self.starred_models.len() >= MAX_STARRED_MODELS {
                self.push_toast("Starred model limit reached (32).", true);
                cx.notify();
                return;
            }
            self.starred_models.insert(key);
            true
        };
        let _ = self.runtime.settings().set_model_starred(
            harness_id,
            model_id,
            starred,
            sage_core::time::now_millis(),
        );
        cx.notify();
    }

    pub(super) fn on_harnesses_updated(&mut self, cx: &mut Context<Self>) {
        if let HostId::Remote(iid) = self.active_host_id() {
            return self.spawn_remote_resync(iid, cx);
        }
        self.set_harnesses(self.runtime.harness_definitions());
        self.refresh_new_thread_defaults();
        if !self.apply_default_agent_to_active_untouched_draft() {
            let preferred = self
                .runtime
                .settings()
                .new_chat_defaults()
                .ok()
                .and_then(|d| d.harness_id.map(|h| (h, d.model_id, d.effort)));
            self.sync_selected_harness_and_model(preferred);
        }
        self.runtime
            .engine()
            .set_preferred_harness_id(self.selected_harness_id.clone());
        if let Some(hid) = self.selected_harness_id.clone()
            && self.cached_models_for_harness(&hid).is_empty()
        {
            let known = self
                .runtime
                .known_models_for_harness(self.active_host_id(), &hid);
            if !known.is_empty() {
                self.apply_probed_models_for_harness(hid, known);
            } else if !sage_acp_core::known_harness_spec(&hid)
                .is_some_and(|spec| spec.usage_probe_on_demand_only)
                && self
                    .models_auto_attempted
                    .insert((self.active_host_id(), hid.clone()))
            {
                self.request_harness_models_async(hid, cx);
            }
        }
    }
}
