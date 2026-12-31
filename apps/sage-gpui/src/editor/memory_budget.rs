//! Owner-deduplicated byte memory budget (`#1405`) and `#1385` soak accounting for `EditorView`.
//!
//! Enforces aggregate byte caps across clean code tabs (deduplicating split `CodeDocument`
//! owners), inactive diff tabs (deduplicating shared `Arc<PreparedPatch>`), decoded image
//! buffers, and parked undo histories (`ParkedUndoMap`), while never evicting dirty/conflicting
//! views and guaranteeing zero retained clean views when Editor sleeps.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, Context, EntityId};
use sage_domain::editor::{DiffLine, FileDiff};
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

use crate::state::EditorTab;

use super::code_document::CodeDocument;
use super::code_tab::CodeTabView;
pub use super::code_tab_state::TabUndoHistory;
use super::diff_tab::DiffTabView;
pub use super::parked_undo::{MAX_PARKED_UNDO_TABS, MAX_PARKED_UNDO_TOTAL_BYTES, ParkedUndoMap};
use super::sides::SideTab;
use super::symbols::DocumentSymbol;
use super::{EditorView, MAX_LIVE_CLEAN_VIEWS};

/// Maximum owner-deduplicated bytes retained by clean live views while Editor is awake (`#1405`).
pub const MAX_RETAINED_CLEAN_EDITOR_BYTES: usize = 64 * 1024 * 1024;
/// Clean editor bytes permitted while Editor is asleep (`0` clean live views).
pub const MAX_RETAINED_CLEAN_BYTES_ASLEEP: usize = 0;

/// Read-only memory and lifecycle summary of `EditorView` for `#1385` soak monitoring and `#1405`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorMemorySnapshot {
    pub clean_bytes: usize,
    pub clean_views: usize,
    pub dirty_bytes: usize,
    pub dirty_views: usize,
    pub parked_undo_bytes: usize,
    pub parked_undo_tabs: usize,
    pub active_jobs: usize,
    pub active_subscriptions: usize,
}

/// Evictable owner group used by [`plan_clean_view_evictions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanViewGroup<K> {
    pub group_id: String,
    pub last_used: u64,
    pub keys: Vec<K>,
    pub view_count: usize,
    pub bytes: usize,
    pub protected: bool,
}

/// Pure LRU eviction planner returning keys to evict until both `count_budget` and
/// `byte_budget` are satisfied without evicting protected groups.
pub fn plan_clean_view_evictions<K: Clone>(
    groups: &[CleanViewGroup<K>],
    count_budget: usize,
    byte_budget: usize,
) -> Vec<K> {
    let mut clean_views: usize = groups.iter().map(|g| g.view_count).sum();
    let mut clean_bytes: usize = groups.iter().map(|g| g.bytes).sum();
    if clean_views <= count_budget && clean_bytes <= byte_budget {
        return Vec::new();
    }
    let mut candidates: Vec<&CleanViewGroup<K>> = groups.iter().filter(|g| !g.protected).collect();
    candidates.sort_by(|a, b| {
        a.last_used
            .cmp(&b.last_used)
            .then(a.group_id.cmp(&b.group_id))
    });

    let mut evicted = Vec::new();
    for group in candidates {
        if clean_views <= count_budget && clean_bytes <= byte_budget {
            break;
        }
        evicted.extend(group.keys.iter().cloned());
        clean_views = clean_views.saturating_sub(group.view_count);
        clean_bytes = clean_bytes.saturating_sub(group.bytes);
    }
    evicted
}

pub fn editor_memory_snapshot(view: &EditorView, cx: &App) -> EditorMemorySnapshot {
    let mut snap = EditorMemorySnapshot {
        parked_undo_bytes: view.parked_undo_history.total_bytes(),
        parked_undo_tabs: view.parked_undo_history.len(),
        active_subscriptions: view.code_tabs.len(),
        ..Default::default()
    };
    let mut seen_docs = HashSet::<EntityId>::new();
    let mut seen_patches = HashSet::<usize>::new();

    for (key, (tab_view, _)) in &view.code_tabs {
        let dirty = view.is_live_view_dirty(key, cx);
        let tab = tab_view.read(cx);
        let doc_ent = &tab.document;
        let doc_id = doc_ent.entity_id();
        let doc = doc_ent.read(cx);
        let mut bytes = code_tab_own_bytes(tab, cx);
        if seen_docs.insert(doc_id) {
            bytes = bytes.saturating_add(code_document_bytes(doc));
            snap.active_jobs += code_document_jobs(doc);
        }
        if dirty {
            snap.dirty_views += 1;
            snap.dirty_bytes = snap.dirty_bytes.saturating_add(bytes);
        } else {
            snap.clean_views += 1;
            snap.clean_bytes = snap.clean_bytes.saturating_add(bytes);
        }
    }

    for (key, diff_view) in &view.diff_tabs {
        let dirty = view.is_live_view_dirty(key, cx);
        let d = diff_view.read(cx);
        let bytes = diff_tab_bytes(d, &mut seen_patches);
        snap.active_jobs += diff_tab_jobs(d);
        if dirty {
            snap.dirty_views += 1;
            snap.dirty_bytes = snap.dirty_bytes.saturating_add(bytes);
        } else {
            snap.clean_views += 1;
            snap.clean_bytes = snap.clean_bytes.saturating_add(bytes);
        }
    }

    for (_, diff_view) in &view.unfinished_reviews {
        let d = diff_view.read(cx);
        let bytes = diff_tab_bytes(d, &mut seen_patches);
        snap.active_jobs += diff_tab_jobs(d);
        snap.dirty_views += 1;
        snap.dirty_bytes = snap.dirty_bytes.saturating_add(bytes);
    }

    for (key, img_view) in &view.image_tabs {
        let dirty = view.is_live_view_dirty(key, cx);
        let img = img_view.read(cx);
        let bytes = img.estimated_bytes();
        snap.active_jobs += usize::from(img.has_active_job());
        if dirty {
            snap.dirty_views += 1;
            snap.dirty_bytes = snap.dirty_bytes.saturating_add(bytes);
        } else {
            snap.clean_views += 1;
            snap.clean_bytes = snap.clean_bytes.saturating_add(bytes);
        }
    }
    snap
}

pub fn editor_owner_memory_stats(view: &EditorView, cx: &App) -> Vec<OwnerMemoryStat> {
    let snap = editor_memory_snapshot(view, cx);
    let (clean_cap_bytes, clean_cap_count) = if view.editor_asleep {
        (MAX_RETAINED_CLEAN_BYTES_ASLEEP as u64, 0)
    } else {
        (MAX_RETAINED_CLEAN_EDITOR_BYTES as u64, MAX_LIVE_CLEAN_VIEWS)
    };
    vec![
        OwnerMemoryStat {
            owner_key: "editor.clean_views".to_owned(),
            class: OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: snap.clean_bytes as u64,
            live_count: snap.clean_views,
            cap_bytes: Some(clean_cap_bytes),
            cap_count: Some(clean_cap_count),
            active_jobs: 0,
            active_subscriptions: 0,
        },
        OwnerMemoryStat {
            owner_key: "editor.dirty_views".to_owned(),
            class: OwnerRetentionClass::ActiveCommand,
            live_bytes: snap.dirty_bytes as u64,
            live_count: snap.dirty_views,
            cap_bytes: None,
            cap_count: None,
            active_jobs: snap.active_jobs,
            active_subscriptions: snap.active_subscriptions,
        },
        OwnerMemoryStat {
            owner_key: "editor.parked_undo".to_owned(),
            class: OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: snap.parked_undo_bytes as u64,
            live_count: snap.parked_undo_tabs,
            cap_bytes: Some(MAX_PARKED_UNDO_TOTAL_BYTES as u64),
            cap_count: Some(MAX_PARKED_UNDO_TABS),
            active_jobs: 0,
            active_subscriptions: 0,
        },
    ]
}

pub(super) fn enforce_editor_memory_budget(view: &mut EditorView, cx: &mut Context<EditorView>) {
    let asleep = view.editor_asleep;
    let (count_budget, byte_budget) = if asleep {
        (0, MAX_RETAINED_CLEAN_BYTES_ASLEEP)
    } else {
        (MAX_LIVE_CLEAN_VIEWS, MAX_RETAINED_CLEAN_EDITOR_BYTES)
    };
    let visible = if asleep {
        [None, None]
    } else {
        view.state.read(cx).visible_active_side_tabs()
    };
    let is_protected = |key: &SideTab| {
        (!asleep && key.1 == EditorTab::REVIEW_ID) || visible.iter().flatten().any(|v| v == key)
    };

    let mut groups: Vec<CleanViewGroup<SideTab>> = Vec::new();
    let mut seen_patches = HashSet::<usize>::new();

    // Group clean code tabs by shared CodeDocument owner so hidden split copies evict together.
    let mut code_by_doc: HashMap<EntityId, Vec<(SideTab, bool, usize, usize)>> = HashMap::new();
    for (key, (tab_view, _)) in &view.code_tabs {
        if view.is_live_view_dirty(key, cx) {
            continue;
        }
        let tab = tab_view.read(cx);
        let doc_id = tab.document.entity_id();
        let doc_bytes = code_document_bytes(tab.document.read(cx));
        let own_bytes = code_tab_own_bytes(tab, cx);
        code_by_doc.entry(doc_id).or_default().push((
            key.clone(),
            is_protected(key),
            own_bytes,
            doc_bytes,
        ));
    }
    for (doc_id, entries) in code_by_doc {
        let any_protected = entries.iter().any(|(_, prot, _, _)| *prot);
        let doc_bytes = entries.first().map_or(0, |(_, _, _, db)| *db);
        if !any_protected {
            let last_used = entries
                .iter()
                .map(|(k, _, _, _)| view.tab_last_used.get(&k.1).copied().unwrap_or(0))
                .max()
                .unwrap_or(0);
            let total_bytes: usize =
                doc_bytes.saturating_add(entries.iter().map(|(_, _, own, _)| *own).sum::<usize>());
            groups.push(CleanViewGroup {
                group_id: format!("code-doc-{doc_id:?}"),
                last_used,
                view_count: entries.len(),
                keys: entries.into_iter().map(|(k, _, _, _)| k).collect(),
                bytes: total_bytes,
                protected: false,
            });
        } else {
            let mut counted_doc = false;
            for (key, prot, own_bytes, _) in entries {
                let bytes = if prot && !counted_doc {
                    counted_doc = true;
                    own_bytes.saturating_add(doc_bytes)
                } else {
                    own_bytes
                };
                groups.push(CleanViewGroup {
                    group_id: format!("code-{}-{}", key.0 as u8, key.1),
                    last_used: view.tab_last_used.get(&key.1).copied().unwrap_or(0),
                    view_count: 1,
                    keys: vec![key],
                    bytes,
                    protected: prot,
                });
            }
        }
    }

    for (key, diff_view) in &view.diff_tabs {
        if view.is_live_view_dirty(key, cx) {
            continue;
        }
        let bytes = diff_tab_bytes(diff_view.read(cx), &mut seen_patches);
        groups.push(CleanViewGroup {
            group_id: format!("diff-{}-{}", key.0 as u8, key.1),
            last_used: view.tab_last_used.get(&key.1).copied().unwrap_or(0),
            view_count: 1,
            keys: vec![key.clone()],
            bytes,
            protected: is_protected(key),
        });
    }

    for (key, img_view) in &view.image_tabs {
        if view.is_live_view_dirty(key, cx) {
            continue;
        }
        let bytes = img_view.read(cx).estimated_bytes();
        groups.push(CleanViewGroup {
            group_id: format!("img-{}-{}", key.0 as u8, key.1),
            last_used: view.tab_last_used.get(&key.1).copied().unwrap_or(0),
            view_count: 1,
            keys: vec![key.clone()],
            bytes,
            protected: is_protected(key),
        });
    }

    for key in plan_clean_view_evictions(&groups, count_budget, byte_budget) {
        view.evict_live_view(&key, cx);
    }
}

fn code_document_bytes(doc: &CodeDocument) -> usize {
    let loaded_extra = doc
        .loaded_shared
        .as_ref()
        .filter(|s| s.as_ptr() != doc.saved_content.as_ptr())
        .map_or(0, |s| s.len());
    let display_bytes = doc.display_override.as_ref().map_or(0, |d| d.text.len());
    let diff_bytes = doc.last_diff.as_ref().map_or(0, estimate_file_diff_bytes);
    let sym_bytes = doc
        .symbols
        .as_ref()
        .map_or(0, |s| s.len() * std::mem::size_of::<DocumentSymbol>());
    doc.text
        .len()
        .saturating_add(doc.saved_content.len())
        .saturating_add(loaded_extra)
        .saturating_add(display_bytes)
        .saturating_add(doc.snapshot_cache.cached_bytes())
        .saturating_add(doc.base_edits.estimated_bytes())
        .saturating_add(doc.undo_history.total_bytes())
        .saturating_add(diff_bytes)
        .saturating_add(sym_bytes)
}

fn code_document_jobs(doc: &CodeDocument) -> usize {
    usize::from(doc.load_task.is_some())
        + usize::from(doc.save_task.is_some())
        + usize::from(doc.save_as_task.is_some())
        + usize::from(doc.gutter_task.is_some())
        + usize::from(doc.disk_sync_task.is_some())
        + usize::from(doc.auto_save_task.is_some())
}

fn code_tab_own_bytes(tab: &CodeTabView, cx: &App) -> usize {
    tab.editor.read(cx).text().len()
}

fn diff_tab_bytes(view: &DiffTabView, seen_patches: &mut HashSet<usize>) -> usize {
    let patch_bytes = match &view.patch {
        Some(Ok(patch)) => {
            let ptr = Arc::as_ptr(patch) as usize;
            if seen_patches.insert(ptr) {
                patch.byte_size()
            } else {
                0
            }
        }
        _ => 0,
    };
    patch_bytes.saturating_add(view.surface.estimated_bytes())
}

fn diff_tab_jobs(view: &DiffTabView) -> usize {
    usize::from(view.diff_task.is_some())
        + usize::from(view.prepare_task.is_some())
        + usize::from(view.syntax_task.is_some())
        + usize::from(view.busy)
}

fn estimate_file_diff_bytes(diff: &FileDiff) -> usize {
    diff.hunks
        .iter()
        .map(|h| {
            h.header.len()
                + h.lines
                    .iter()
                    .map(|l| l.text.len() + l.kind.len() + std::mem::size_of::<DiffLine>())
                    .sum::<usize>()
        })
        .sum()
}
