use std::cell::RefCell;
use std::collections::HashSet;

use gpui::EntityId;
use sage_workbench_store::{PinnedAppRecord, PinnedAppScope};

use crate::browser::{origin_of_url, validate_and_normalize_url};
use crate::state::BrowserTabMeta;

thread_local! {
    static SEEN_PINNED_REV: RefCell<Vec<(EntityId, u64)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn note_pinned_rev_changed(entity_id: EntityId, rev: u64) -> bool {
    SEEN_PINNED_REV.with(|cell| {
        let mut list = cell.borrow_mut();
        if let Some((_, prev)) = list.iter_mut().find(|(id, _)| *id == entity_id) {
            return std::mem::replace(prev, rev) != rev;
        }
        if list.len() >= 16 {
            list.remove(0);
        }
        list.push((entity_id, rev));
        true
    })
}

pub(super) fn match_keep_alive_tab_ids(
    tabs: &[BrowserTabMeta],
    pinned: &[PinnedAppRecord],
) -> HashSet<u64> {
    let norm = |s: &str| {
        validate_and_normalize_url(s).map_or_else(|_| s.trim().to_owned(), |u| u.to_string())
    };
    let mut matched = HashSet::new();
    for app in pinned.iter().filter(|a| a.keep_alive).take(2) {
        let app_url = norm(&app.url);
        let pick = |exact: bool| {
            tabs.iter().find_map(|t| {
                let u = t.url.as_deref()?;
                let scope = app.scope == PinnedAppScope::Global || app.project_id == t.project_id;
                let ok = if exact {
                    norm(u) == app_url
                } else {
                    origin_of_url(u).as_deref() == Some(app.allowed_origin.as_str())
                };
                (!matched.contains(&t.id) && scope && ok).then_some(t.id)
            })
        };
        if let Some(id) = pick(true).or_else(|| pick(false)) {
            matched.insert(id);
        }
    }
    matched
}
