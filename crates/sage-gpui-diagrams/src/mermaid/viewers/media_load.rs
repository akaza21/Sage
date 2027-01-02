//! Off-thread media loader, byte-bounded Canvas thumbnail LRU cache, and animated frame-0 pause (`#1391`, `#1419`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Context, Entity, FocusHandle, Global, RenderImage, Task};
use sage_core::artifacts::{ArtifactMediaManifest, ArtifactMediaSource};
use sage_core::limits::THUMBNAIL_CACHE_MAX_BYTES;

use super::super::chosen_zoom::StagePlace;
pub use super::media_decode::load_media_image_raw;
pub(super) use super::media_decode::{
    LoadedMediaImage, load_and_decode, load_and_decode_thumbnail, resolve_manifest_local_path,
};
use sage_gpui_core::image_helpers::drop_render_image;
use sage_gpui_core::popover::{BoundsCell, PopoverAnchor};
use sage_gpui_core::state::WorkbenchState;

pub(super) const MAX_CANVAS_THUMBS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BackdropMode {
    #[default]
    Auto,
    Checker,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaMenu {
    Zoom,
    Overflow,
}

const MAX_KEPT_BACKDROPS: usize = 64;

#[derive(Default)]
struct ChosenBackdrops(VecDeque<(StagePlace, BackdropMode)>);

impl Global for ChosenBackdrops {}

fn chosen_backdrop(place: &StagePlace, cx: &App) -> Option<BackdropMode> {
    cx.try_global::<ChosenBackdrops>()?
        .0
        .iter()
        .find(|(at, _)| at == place)
        .map(|(_, mode)| *mode)
}

pub(super) fn keep_backdrop(place: &StagePlace, mode: BackdropMode, cx: &mut App) {
    let kept = &mut cx.default_global::<ChosenBackdrops>().0;
    kept.retain(|(at, _)| at != place);
    if kept.len() >= MAX_KEPT_BACKDROPS {
        kept.pop_front();
    }
    kept.push_back((place.clone(), mode));
}

pub(super) struct MediaUiState {
    pub place: StagePlace,
    pub canvas_mode: bool,
    pub backdrop: BackdropMode,
    pub open_menu: Option<MediaMenu>,
    pub menu_anchor: Option<PopoverAnchor>,
    pub zoom_bounds: BoundsCell,
    pub more_bounds: BoundsCell,
    pub annotate_mode: bool,
    pub playing: bool,
    pub hovered: bool,
    pub focus: FocusHandle,
}

impl MediaUiState {
    pub(super) fn new(place: StagePlace, cx: &mut Context<Self>) -> Self {
        let backdrop = chosen_backdrop(&place, cx).unwrap_or_default();
        Self {
            place,
            canvas_mode: false,
            backdrop,
            open_menu: None,
            menu_anchor: None,
            zoom_bounds: BoundsCell::default(),
            more_bounds: BoundsCell::default(),
            annotate_mode: false,
            playing: true,
            hovered: false,
            focus: cx.focus_handle().tab_stop(true),
        }
    }
}

pub(super) struct MediaImageState {
    key: Option<u64>,
    source_key: Option<u64>,
    pub loaded: Option<LoadedMediaImage>,
    pub error: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    task: Option<Task<()>>,
}

impl MediaImageState {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|t, cx| {
            if let Some(cancel) = t.cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            t.task = None;
            t.drop_images(cx);
        })
        .detach();
        Self {
            key: None,
            source_key: None,
            loaded: None,
            error: None,
            cancel: None,
            task: None,
        }
    }

    pub(super) fn is_loading(&self) -> bool {
        self.task.is_some()
    }

    fn drop_images(&mut self, cx: &mut App) {
        if let Some(old) = self.loaded.take() {
            drop_loaded(old, cx);
        }
    }

    pub(super) fn sync(
        &mut self,
        pid: &str,
        raw: &str,
        st: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = raw.trim();
        let (host, ws_rev, rt) = {
            let s = st.read(cx);
            let rev = is_workspace_manifest(trimmed).then_some(s.git_revision);
            (s.active_host_id(), rev, s.runtime.clone())
        };
        let source_key = media_cache_key(host, pid, trimmed, None);
        let key = media_cache_key(host, pid, trimmed, ws_rev);
        if self.key == Some(key) {
            return;
        }
        if let Some(prev) = self.cancel.take() {
            prev.store(true, Ordering::Release);
        }
        let same_source = self.source_key == Some(source_key);
        (self.key, self.source_key, self.error) = (Some(key), Some(source_key), None);
        if !same_source {
            self.drop_images(cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        let pid = pid.to_owned();
        let (svg, text) = (cx.svg_renderer(), trimmed.to_owned());
        self.task = Some(cx.spawn(async move |this, cx| {
            let job = async move { load_and_decode(&rt, &pid, &text, svg, &cancel) };
            let mut res = Some(cx.background_executor().spawn(job).await);
            let updated = this.update(cx, |this, cx| {
                let Some(res) = res.take() else { return };
                if this.key != Some(key) {
                    if let Ok(ok) = res {
                        drop_loaded(ok, cx);
                    }
                    return;
                }
                this.task = None;
                this.cancel = None;
                this.drop_images(cx);
                (this.loaded, this.error) = match res {
                    Ok(ok) => (Some(ok), None),
                    Err(e) => (None, Some(e)),
                };
                cx.notify();
            });
            if updated.is_err()
                && let Some(Ok(ok)) = res
            {
                cx.update(|cx| drop_loaded(ok, cx));
            }
        }));
    }
}

struct CachedThumbEntry {
    image: Arc<RenderImage>,
    bytes: usize,
    _version_tag: Option<String>,
}

pub(super) struct CanvasThumbCache {
    thumbs: HashMap<u64, CachedThumbEntry>,
    order: VecDeque<u64>,
    total_bytes: usize,
    pending: HashSet<u64>,
    failed: HashSet<u64>,
    cancel: Arc<AtomicBool>,
}

impl CanvasThumbCache {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|t, cx| {
            t.cancel.store(true, Ordering::Release);
            for (_, entry) in t.thumbs.drain() {
                drop_render_image(entry.image, cx);
            }
            t.order.clear();
            t.total_bytes = 0;
        })
        .detach();
        Self {
            thumbs: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            pending: HashSet::new(),
            failed: HashSet::new(),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn get(&self, key: u64) -> Option<Arc<RenderImage>> {
        self.thumbs.get(&key).map(|entry| entry.image.clone())
    }

    pub(super) fn ensure(
        &mut self,
        pid: &str,
        raw: &str,
        st: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let trimmed = raw.trim();
        let (host, ws_rev, rt) = {
            let s = st.read(cx);
            let rev = is_workspace_manifest(trimmed).then_some(s.git_revision);
            (s.active_host_id(), rev, s.runtime.clone())
        };
        let key = media_cache_key(host, pid, trimmed, ws_rev);
        if self.thumbs.contains_key(&key) {
            self.order.retain(|k| *k != key);
            self.order.push_back(key);
            return key;
        }
        if self.pending.contains(&key) || self.failed.contains(&key) {
            return key;
        }
        self.pending.insert(key);
        let pid = pid.to_owned();
        let (svg, text) = (cx.svg_renderer(), trimmed.to_owned());
        let cancel = Arc::clone(&self.cancel);
        cx.spawn(async move |this, cx| {
            let job = async move { load_and_decode_thumbnail(&rt, &pid, &text, svg, &cancel) };
            let mut res = Some(cx.background_executor().spawn(job).await);
            let updated = this.update(cx, |cache, cx| {
                let Some(res) = res.take() else { return };
                cache.pending.remove(&key);
                match res {
                    Ok((thumb, bytes, version_tag)) => {
                        if let Some(old) = cache.thumbs.insert(
                            key,
                            CachedThumbEntry {
                                image: thumb,
                                bytes,
                                _version_tag: version_tag,
                            },
                        ) {
                            cache.total_bytes = cache.total_bytes.saturating_sub(old.bytes);
                            drop_render_image(old.image, cx);
                        }
                        cache.total_bytes = cache.total_bytes.saturating_add(bytes);
                        cache.order.retain(|k| *k != key);
                        cache.order.push_back(key);
                        while (cache.thumbs.len() > MAX_CANVAS_THUMBS
                            || cache.total_bytes > THUMBNAIL_CACHE_MAX_BYTES)
                            && cache.order.len() > 1
                        {
                            if let Some(evicted) = cache.order.pop_front()
                                && let Some(old) = cache.thumbs.remove(&evicted)
                            {
                                cache.total_bytes = cache.total_bytes.saturating_sub(old.bytes);
                                drop_render_image(old.image, cx);
                            }
                        }
                    }
                    Err(_) => {
                        if cache.failed.len() >= 128 {
                            cache.failed.clear();
                        }
                        cache.failed.insert(key);
                    }
                }
                cx.notify();
            });
            if updated.is_err()
                && let Some(Ok((thumb, _, _))) = res
            {
                cx.update(|cx| drop_render_image(thumb, cx));
            }
        })
        .detach();
        key
    }
}

fn is_workspace_manifest(trimmed: &str) -> bool {
    ArtifactMediaManifest::parse(trimmed)
        .is_some_and(|m| m.source == ArtifactMediaSource::Workspace)
}

fn media_cache_key(
    host: sage_host_protocol::id::HostId,
    pid: &str,
    trimmed: &str,
    ws_rev: Option<u64>,
) -> u64 {
    let mut h = DefaultHasher::new();
    (host, pid, trimmed, ws_rev).hash(&mut h);
    h.finish()
}

fn drop_loaded(old: LoadedMediaImage, cx: &mut App) {
    drop_render_image(old.animated, cx);
    if let Some(p) = old.paused_frame {
        drop_render_image(p, cx);
    }
}
