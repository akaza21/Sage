//! Bounded MRU tab history and sequential / MRU tab cycling for Editor mode.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Context, EntityId, Global};
use sage_domain::chat::WorkbenchWindowMode;

use crate::state::{EditorSideAt, EditorTab, MAX_EDITOR_TABS, WorkbenchState};

const MRU_CYCLE_BURST: Duration = Duration::from_millis(1500);
const MAX_MRU_BUCKETS: usize = 64;

type MruKey = (EntityId, Option<String>, EditorSideAt);
type MruBucket = (Vec<String>, Option<(usize, String, Instant)>);

#[derive(Default)]
struct EditorMruHistory(HashMap<MruKey, MruBucket>);

impl Global for EditorMruHistory {}

impl WorkbenchState {
    pub fn next_editor_tab(&mut self, cx: &mut Context<Self>) {
        self.step_editor_tab(true, cx);
    }

    pub fn previous_editor_tab(&mut self, cx: &mut Context<Self>) {
        self.step_editor_tab(false, cx);
    }

    fn step_editor_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.window_mode != WorkbenchWindowMode::Editor || self.editor_tabs.len() <= 1 {
            return;
        }
        let len = self.editor_tabs.len();
        let cur = self
            .active_editor_tab_id
            .as_deref()
            .and_then(|id| self.editor_tabs.iter().position(|t| t.id == id))
            .unwrap_or(0);
        let next = (cur + if forward { 1 } else { len - 1 }) % len;
        self.active_editor_tab_id = Some(self.editor_tabs[next].id.clone());
        self.sync_mru_for(cx.entity_id(), true, cx);
        self.finish_tab_cycle(cx);
    }

    pub fn cycle_mru_editor_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.window_mode != WorkbenchWindowMode::Editor || self.editor_tabs.len() <= 1 {
            return;
        }
        if let Some(target) = self.mru_step_or_sync(cx.entity_id(), Some(forward), false, cx) {
            self.active_editor_tab_id = Some(target);
            self.finish_tab_cycle(cx);
        }
    }

    fn finish_tab_cycle(&mut self, cx: &mut Context<Self>) {
        self.ask_editor_focus();
        self.show_editor_code();
        self.save_editor_tabs_soon(cx);
        cx.notify();
    }

    pub(crate) fn sync_mru_for(&self, state_id: EntityId, force: bool, cx: &mut App) {
        self.mru_step_or_sync(state_id, None, force, cx);
    }

    pub fn active_editor_scroll_top(&self) -> Option<f64> {
        let id = self.active_editor_tab_id.as_deref()?;
        Some(self.editor_place(self.active_editor_side(), id)?.scroll_top)
    }

    pub fn editor_mru_tab_ids(&self, state_id: EntityId, cx: &App) -> Vec<String> {
        let key = self.mru_key(state_id);
        let mut bucket = cx
            .try_global::<EditorMruHistory>()
            .and_then(|m| m.0.get(&key))
            .cloned()
            .unwrap_or_default();
        sync_bucket(
            &mut bucket,
            &self.editor_tabs,
            self.active_editor_tab_id.as_deref(),
            false,
        );
        bucket.0
    }

    fn mru_key(&self, state_id: EntityId) -> MruKey {
        (
            state_id,
            self.active_project.as_ref().map(|p| p.id.clone()),
            self.active_editor_side(),
        )
    }

    fn mru_step_or_sync(
        &self,
        state_id: EntityId,
        step: Option<bool>,
        force: bool,
        cx: &mut App,
    ) -> Option<String> {
        let key = self.mru_key(state_id);
        let active = self.active_editor_tab_id.as_deref();
        let now = cx.background_executor().now();
        let tabs = &self.editor_tabs;
        let mru = cx.default_global::<EditorMruHistory>();
        if mru.0.len() >= MAX_MRU_BUCKETS && !mru.0.contains_key(&key) {
            mru.0.clear();
        }
        let bucket = mru.0.entry(key).or_default();
        let cont = step.is_some()
            && bucket.1.as_ref().is_some_and(|(c, id, at)| {
                now.saturating_duration_since(*at) <= MRU_CYCLE_BURST
                    && active == Some(id.as_str())
                    && bucket.0.get(*c).is_some_and(|e| e == id)
            });
        let promote = force
            || (step.is_some() && !cont)
            || (step.is_none()
                && bucket
                    .1
                    .as_ref()
                    .is_none_or(|(_, id, _)| active != Some(id.as_str())));
        sync_bucket(bucket, tabs, active, promote);
        step.map(|fwd| {
            let len = bucket.0.len();
            let cur = bucket.1.as_ref().filter(|_| cont).map_or(0, |(c, _, _)| *c);
            let next = (cur + if fwd { 1 } else { len - 1 }) % len;
            let target = bucket.0[next].clone();
            bucket.1 = Some((next, target.clone(), now));
            target
        })
    }
}

fn sync_bucket(bucket: &mut MruBucket, tabs: &[EditorTab], active: Option<&str>, promote: bool) {
    bucket.0.retain(|id| tabs.iter().any(|t| t.id == *id));
    for tab in tabs {
        if !bucket.0.contains(&tab.id) {
            bucket.0.push(tab.id.clone());
        }
    }
    bucket.0.truncate(MAX_EDITOR_TABS);
    if promote {
        bucket.1 = None;
        if let Some(id) = active {
            bucket.0.retain(|e| e != id);
            bucket.0.insert(0, id.to_owned());
            bucket.0.truncate(MAX_EDITOR_TABS);
        }
    }
}
