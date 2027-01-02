//! Live-view eviction, sleep lifecycle, syntax-tree trimming, and moved-document tracking.

use std::sync::atomic::Ordering;

use gpui::{App, Context};
use sage_domain::resource::ResourceRef;
use sage_workbench_store::EditorPlace;

use sage_gpui_core::state::EditorTab;

use super::DiffPlace;
use super::code_document::{CodeDocument, SaveReason};
use super::sides::SideTab;

impl super::EditorView {
    pub fn live_view_counts(&self, cx: &App) -> (usize, usize) {
        self.code_tabs
            .keys()
            .chain(self.diff_tabs.keys())
            .chain(self.image_tabs.keys())
            .fold((0, 0), |(clean, dirty), key| {
                if self.is_live_view_dirty(key, cx) {
                    (clean, dirty + 1)
                } else {
                    (clean + 1, dirty)
                }
            })
    }

    pub fn diff_reload_count(&self, cx: &App) -> u64 {
        self.diff_tabs
            .values()
            .map(|v| v.read(cx).reload_count)
            .sum()
    }

    pub(super) fn is_live_view_dirty(&self, key: &SideTab, cx: &App) -> bool {
        self.state.read(cx).is_editor_tab_unsaved(key.0, &key.1)
            || self.closing_tabs.as_ref().is_some_and(|c| c.asked == key.1)
            || self.code_tabs.get(key).is_some_and(|(v, _)| {
                let d = v.read(cx).document.read(cx);
                d.dirty
                    || d.saving
                    || d.confirm_revert
                    || d.conflict.is_some()
                    || d.is_deleted
                    || d.unreadable.is_some()
            })
            || self.diff_tabs.get(key).is_some_and(|v| {
                let d = v.read(cx);
                d.is_unfinished(cx) || d.confirm_undo.is_some()
            })
    }

    pub fn active_code_text(&self, cx: &App) -> Option<String> {
        self.active_code_view(cx)
            .map(|v| v.read(cx).editor.read(cx).text().to_string())
    }

    pub fn active_diff_rows(&self, cx: &App) -> Option<Vec<String>> {
        let view = self.active_diff_view(cx)?;
        let prepared = view.read(cx).surface.prepared.as_ref()?;
        Some(
            (0..prepared.rows.len())
                .filter_map(|i| prepared.row_raw_text(i))
                .collect(),
        )
    }

    pub fn editor_owner_memory_stats(
        &self,
        cx: &App,
    ) -> Vec<sage_resource_monitor::OwnerMemoryStat> {
        super::memory_budget::editor_owner_memory_stats(self, cx)
    }

    pub fn sleep_clean_views(&mut self, cx: &mut Context<Self>) {
        self.editor_asleep = true;
        self.enforce_live_view_budget(cx);
        self.parked_undo_history
            .trim_to_budget(super::memory_budget::MAX_PARKED_UNDO_TOTAL_BYTES);
        self.recent_code_tabs
            .retain(|tab| self.code_tabs.contains_key(tab));
        self.seen_in_visit
            .1
            .retain(|tab| self.code_tabs.contains_key(tab));
        self.state
            .read(cx)
            .runtime
            .shared_diff_cache()
            .trim_on_sleep();
        if self.active_code_view(cx).is_none() {
            self.rail
                .update(cx, |rail, cx| rail.follow_file(None, None, cx));
        }
        cx.notify();
    }

    pub(super) fn evict_live_view(&mut self, key: &SideTab, cx: &mut Context<Self>) {
        self.seen_in_visit.1.remove(key);
        if let Some((view, _)) = self.code_tabs.remove(key) {
            let doc_ent = view.read(cx).document.clone();
            let place = {
                let (v, doc) = (view.read(cx), doc_ent.read(cx));
                let ed = v.editor.read(cx);
                let p = EditorPlace {
                    cursor: ed.selected_range().end,
                    scroll_top: ed.scroll_y_f64(),
                };
                (!doc.loading && doc.loads == v.shown_load).then(|| (v.side, doc.tab_id.clone(), p))
            };
            if let Some((side, id, p)) = place
                && self.state.read(cx).editor_place(side, &id) != Some(p)
            {
                self.state
                    .update(cx, |st, cx| st.record_editor_place(side, &id, p, cx));
            }
            if !self.code_tabs.keys().any(|(_, id)| id == &key.1) {
                let history = doc_ent.update(cx, |doc, _| {
                    doc.snapshot_cache.clear();
                    doc.lsp.close();
                    doc.undo_history.stamp_tip(&doc.text.0);
                    std::mem::take(&mut doc.undo_history)
                });
                self.parked_undo_history.park(key.1.clone(), history);
            }
            self.recent_code_tabs.retain(|tab| tab != key);
        }
        if let Some(view) = self.image_tabs.remove(key) {
            view.update(cx, |image, cx| image.clear_image(cx));
        }
        if let Some(view) = self.diff_tabs.remove(key) {
            self.focused_diff_tab.take_if(|tab| tab == key);
            let place = {
                let v = view.read(cx);
                (v.tab_id != EditorTab::REVIEW_ID).then(|| DiffPlace {
                    scope: v.scope.clone(),
                    split_mode: Some(v.split_mode),
                })
            };
            if let Some(place) = place {
                self.parked_diff_places.insert(key.clone(), place);
            }
            view.update(cx, |diff, cx| diff.release_for_eviction(cx));
        }
    }

    pub(super) fn tell_server_of_returned_tab(&mut self, shown: &SideTab, cx: &mut Context<Self>) {
        let (visit, seen) = &mut self.seen_in_visit;
        let current = self.rail.read(cx).visits;
        if std::mem::replace(visit, current) != current {
            seen.clear();
        }
        if seen.contains(shown) {
            return;
        }
        seen.retain(|tab| self.code_tabs.contains_key(tab));
        seen.insert(shown.clone());
        if let Some((view, _)) = self.code_tabs.get(shown) {
            let document = view.read(cx).document.clone();
            document.update(cx, |document, cx| {
                if !document.loading {
                    document.sync_lsp_loaded(false, cx);
                }
            });
        }
    }

    pub(super) fn drop_syntax_trees_of_old_tabs(
        &mut self,
        shown: &SideTab,
        cx: &mut Context<Self>,
    ) {
        let (mut text_len, recent) = (0usize, &mut self.recent_code_tabs);
        if recent.last() == Some(shown) {
            return;
        }
        recent.retain(|tab| tab != shown && self.code_tabs.contains_key(tab));
        recent.push(shown.clone());
        let old = recent
            .iter()
            .rposition(|tab| {
                text_len += self
                    .code_tabs
                    .get(tab)
                    .map_or(0, |(v, _)| v.read(cx).editor.read(cx).text().len());
                text_len > super::view_tabs::MAX_TEXT_WITH_SYNTAX_TREES
            })
            .map_or(0, |last| last + 1);
        for tab in recent.drain(
            ..old.min(
                recent
                    .len()
                    .saturating_sub(super::view_tabs::MAX_SHOWN_SIDES),
            ),
        ) {
            if let Some((view, _)) = self.code_tabs.get(&tab) {
                view.update(cx, |v, cx| {
                    let lang = if v.large_file.plain_text {
                        "text"
                    } else {
                        v.language
                    };
                    super::code_options::drop_editor_syntax_tree(&v.editor, lang, cx);
                });
            }
        }
    }
}

impl CodeDocument {
    pub(super) fn follow_moved_file(
        &mut self,
        tab_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        if self.resource == resource {
            return;
        }
        self.tab_id = tab_id;
        let old = std::mem::replace(&mut self.resource, resource);
        self.lsp.close();
        self.lsp_gen.fetch_add(1, Ordering::AcqRel);
        self.disk_sync_task = None;
        self.sync_lsp_loaded(false, cx);
        self.read_symbols(cx);
        self.refresh_git_gutter(cx);
        if self.loading || self.load_error.is_some() {
            return self.spawn_load_document(cx);
        }
        if !self.saving {
            self.forget_stored_text(old, cx);
            self.keep_copy_soon(cx);
            if self.conflict.take().is_some() && !std::mem::take(&mut self.is_deleted) {
                self.save(SaveReason::Asked, cx);
            }
        }
    }
}
