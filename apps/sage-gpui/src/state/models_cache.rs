//! Bounded LRU cache and off-UI-thread async refresh for harness model catalogs,
//! starred models, and thinking effort selection (0ms optimistic harness switching).

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::ModelOption;

use super::WorkbenchState;

const MAX_CACHED_HARNESS_MODELS: usize = 16;
const MAX_STARRED_MODELS: usize = 32;

impl WorkbenchState {
    /// O(1) read of cached models for `harness_id` — safe to call inside GPUI `render()`.
    pub fn cached_models_for_harness(&self, harness_id: &str) -> &[ModelOption] {
        self.harness_models_cache
            .iter()
            .rev()
            .find(|(id, _)| id == harness_id)
            .map(|(_, models)| models.as_slice())
            .unwrap_or(&[])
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

    /// Immediately switches harness on the UI thread using cached models (0ms stall)
    /// and schedules an off-UI-thread refresh with a generation guard.
    pub fn select_harness_optimistic(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let cached_default =
            ModelOption::launched(self.cached_models_for_harness(&harness_id), None)
                .map(|m| m.id.clone());
        self.selected_harness_id = Some(harness_id.clone());
        self.selected_model_id = cached_default;
        self.selected_effort = None;
        if self.selected_access_mode == Some(SessionAccessMode::FullAccess) {
            self.selected_access_mode = None;
        }
        cx.notify();
        self.request_harness_models_async(harness_id, cx);
    }

    /// Canonical model selector: preserves `selected_effort` only if the newly chosen
    /// model offers it (`ModelOption::lists_effort`), otherwise resets to Default (`None`).
    pub fn select_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let keep_effort = self.selected_effort.as_deref().filter(|eff| {
            let Some(hid) = self.selected_harness_id.as_deref() else {
                return false;
            };
            let cached = self.cached_models_for_harness(hid);
            if !cached.is_empty() {
                cached
                    .iter()
                    .find(|m| m.id == model_id)
                    .is_some_and(|m| m.lists_effort(eff))
            } else {
                self.runtime
                    .known_models_for_harness(hid)
                    .iter()
                    .find(|m| m.id == model_id)
                    .is_some_and(|m| m.lists_effort(eff))
            }
        });
        self.selected_effort = keep_effort.map(str::to_owned);
        self.selected_model_id = Some(model_id);
        cx.notify();
    }

    /// Refreshes `models_for_harness` off the UI thread; stale completions are ignored
    /// via `models_fetch_gen`.
    pub fn request_harness_models_async(&mut self, harness_id: String, cx: &mut Context<Self>) {
        self.models_fetch_gen = self.models_fetch_gen.wrapping_add(1);
        let fetch_gen = self.models_fetch_gen;
        let rt = self.runtime.clone();
        let req_id = harness_id.clone();
        self.models_fetch_task = Some(cx.spawn(async move |this, cx| {
            let hid = req_id.clone();
            let models = cx
                .background_executor()
                .spawn(async move {
                    let models = rt.models_for_harness(&hid);
                    rt.record_probed_commands(&hid);
                    models
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.draft_commands_rev = s.draft_commands_rev.wrapping_add(1);
                if s.models_fetch_gen != fetch_gen {
                    cx.notify();
                    return;
                }
                s.models_fetch_task = None;
                let launched = ModelOption::launched(&models, s.selected_model_id.as_deref())
                    .map(|m| m.id.clone());
                let valid_effort = launched.as_deref().and_then(|mid| {
                    let eff = s.selected_effort.as_deref()?;
                    models
                        .iter()
                        .find(|m| m.id == mid)
                        .filter(|m| m.lists_effort(eff))
                        .map(|_| eff.to_string())
                });
                s.cache_harness_models(req_id.clone(), models);
                if s.selected_harness_id.as_deref() == Some(req_id.as_str())
                    && (s.selected_model_id.is_none() || launched.is_some())
                {
                    s.selected_model_id = launched;
                    s.selected_effort = valid_effort;
                }
                cx.notify();
            });
        }));
    }

    /// Schedules an off-UI-thread refresh for the selected harness if its cache entry is empty.
    pub fn ensure_selected_models_cached(&mut self, cx: &mut Context<Self>) {
        if let Some(hid) = self
            .selected_harness()
            .filter(|h| self.cached_models_for_harness(&h.id).is_empty())
            .map(|h| h.id.clone())
        {
            self.request_harness_models_async(hid, cx);
        }
    }

    pub fn is_model_starred(&self, harness_id: &str, model_id: &str) -> bool {
        self.starred_models
            .contains(&format!("{harness_id}:{model_id}"))
    }

    pub fn toggle_star_model(&mut self, harness_id: &str, model_id: &str, cx: &mut Context<Self>) {
        let key = format!("{harness_id}:{model_id}");
        if !self.starred_models.remove(&key) {
            if self.starred_models.len() >= MAX_STARRED_MODELS {
                self.push_toast("Starred model limit reached (32).", true);
                cx.notify();
                return;
            }
            self.starred_models.insert(key);
        }
        cx.notify();
    }
}
