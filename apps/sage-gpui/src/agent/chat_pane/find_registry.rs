use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, Entity, EntityId, Global, WeakEntity};
use gpui_component::text::TextViewState;

use super::selection_scope::SelectionScope;

const PRUNE_EVERY_REGISTRATIONS: usize = 64;

/// The ranges of `needle_lower` in `haystack`, whatever their case. They follow `haystack`, also
/// where a letter gets longer in lower case.
pub fn find_case_insensitive_ranges(haystack: &str, needle_lower: &str) -> Vec<Range<usize>> {
    if needle_lower.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    if haystack.is_ascii() {
        let lower = haystack.to_ascii_lowercase();
        let found = lower.match_indices(needle_lower);
        return found.map(|(at, text)| at..at + text.len()).collect();
    }
    let mut lower = String::with_capacity(haystack.len());
    let mut origins = Vec::with_capacity(haystack.len() + 1);
    for (at, ch) in haystack.char_indices() {
        lower.extend(ch.to_lowercase());
        origins.resize(lower.len(), at);
    }
    origins.push(haystack.len());
    let found = lower.match_indices(needle_lower);
    found
        .map(|(at, text)| origins[at]..origins[at + text.len()])
        .filter(|range| !range.is_empty())
        .collect()
}

type ItemViews = BTreeMap<usize, WeakEntity<TextViewState>>;
type FindInvalidator = Rc<dyn Fn(&mut App)>;

/// The text views of the transcripts, by item and part, so that Find counts what they show.
#[derive(Default)]
pub struct RenderedFindRegistry {
    views: HashMap<(SelectionScope, String), ItemViews>,
    invalidators: HashMap<SelectionScope, FindInvalidator>,
    registrations_since_prune: usize,
    resting: HashMap<SelectionScope, HashSet<EntityId>>,
}

impl Global for RenderedFindRegistry {}

impl RenderedFindRegistry {
    pub(super) fn set_invalidator(scope: SelectionScope, callback: FindInvalidator, cx: &mut App) {
        let registry = cx.default_global::<Self>();
        registry.invalidators.insert(scope, callback);
    }

    pub(super) fn register_view(
        scope: SelectionScope,
        item_id: &str,
        segment: usize,
        view: WeakEntity<TextViewState>,
        notify_if_changed: bool,
        cx: &mut App,
    ) {
        let registry = cx.default_global::<Self>();
        registry.registrations_since_prune += 1;
        if registry.registrations_since_prune >= PRUNE_EVERY_REGISTRATIONS {
            registry.registrations_since_prune = 0;
            registry.views.retain(|_, views| {
                views.retain(|_, view| view.upgrade().is_some());
                !views.is_empty()
            });
        }
        let id = view.entity_id();
        let views = registry.views.entry((scope, item_id.to_owned()));
        let views = views.or_default();
        views.retain(|_, view| view.upgrade().is_some());
        let last = views.insert(segment, view);
        if notify_if_changed && last.is_none_or(|last| last.entity_id() != id) {
            Self::notify_scope_dirty(scope, cx);
        }
    }

    pub(super) fn set_resting_views(scope: SelectionScope, views: HashSet<EntityId>, cx: &mut App) {
        cx.default_global::<Self>().resting.insert(scope, views);
    }

    pub(super) fn notify_scope_dirty(scope: SelectionScope, cx: &mut App) {
        let registry = cx.try_global::<Self>();
        let callback = registry.and_then(|registry| registry.invalidators.get(&scope).cloned());
        if let Some(callback) = callback {
            callback(cx);
        }
    }

    pub(super) fn clear_scope(scope: SelectionScope, cx: &mut App) {
        let registry = cx.default_global::<Self>();
        registry.views.retain(|(of, _), _| *of != scope);
        registry.resting.remove(&scope);
    }

    pub(super) fn release_scope(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            let registry = cx.global_mut::<Self>();
            registry.views.retain(|(of, _), _| *of != scope);
            registry.resting.remove(&scope);
            registry.invalidators.remove(&scope);
        }
    }

    /// The views of one item, in the order of its parts.
    pub fn views_for_item(
        scope: SelectionScope,
        item_id: &str,
        cx: &App,
    ) -> Vec<(usize, Entity<TextViewState>)> {
        cx.try_global::<Self>()
            .and_then(|registry| registry.views.get(&(scope, item_id.to_owned())))
            .into_iter()
            .flatten()
            .filter_map(|(ix, view)| Some((*ix, view.upgrade()?)))
            .collect()
    }

    pub(super) fn view_of(
        scope: SelectionScope,
        item_id: &str,
        segment: usize,
        cx: &App,
    ) -> Option<Entity<TextViewState>> {
        let registry = cx.try_global::<Self>()?;
        let views = registry.views.get(&(scope, item_id.to_owned()))?;
        views.get(&segment)?.upgrade()
    }

    /// The views that are drawn now, without those of turns far out of sight.
    pub(super) fn all_views_in_scope(
        scope: SelectionScope,
        cx: &App,
    ) -> Vec<(String, usize, Entity<TextViewState>)> {
        let Some(registry) = cx.try_global::<Self>() else {
            return Vec::new();
        };
        let resting = registry.resting.get(&scope);
        (registry.views.iter())
            .filter(|((of, _), _)| *of == scope)
            .flat_map(|((_, item_id), views)| views.iter().map(move |view| (item_id, view)))
            .filter(|(_, (_, view))| !resting.is_some_and(|ids| ids.contains(&view.entity_id())))
            .filter_map(|(item_id, (ix, view))| Some((item_id.clone(), *ix, view.upgrade()?)))
            .collect()
    }
}

pub fn count_text_view_find_matches(
    view: &Entity<TextViewState>,
    needle_lower: &str,
    cx: &App,
) -> usize {
    let shown = view.read(cx).rendered_text();
    find_case_insensitive_ranges(shown.as_str(), needle_lower).len()
}
