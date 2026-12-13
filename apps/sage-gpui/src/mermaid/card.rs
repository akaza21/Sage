//! GPU-native diagram rasterization cache (byte- and frame-bounded LRU `RenderImage` cache
//! with deterministic GPU atlas eviction) and shared clipboard toast helper.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, ClipboardItem, Entity, RenderImage};

use super::svg_safe::rasterize_svg_bytes;
use super::{render_mermaid_svg, render_svg_diagram};
use crate::state::WorkbenchState;

const CACHE_CAP: usize = 24;
const MAX_FRAME_CACHE_CAP: usize = 64;
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const BUDGET_ERR: &str = "Diagram memory budget reached for this view.";

type CacheKey = (u64, usize, bool, bool);
type Dropped = Vec<Arc<RenderImage>>;

#[derive(Clone)]
pub(super) struct CachedDiagram {
    pub(super) render_image: Arc<RenderImage>,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) byte_size: usize,
    pub(super) kind: &'static str,
}

#[derive(Clone)]
pub(super) enum EntryState {
    Pending,
    Ready(Result<CachedDiagram, String>),
}

impl EntryState {
    fn byte_size(&self) -> usize {
        if let Self::Ready(Ok(d)) = self {
            d.byte_size
        } else {
            0
        }
    }

    fn take_image(self) -> Option<Arc<RenderImage>> {
        if let Self::Ready(Ok(d)) = self {
            Some(d.render_image)
        } else {
            None
        }
    }
}

struct CachedEntry(CacheKey, u64, EntryState);

struct DiagramCache {
    entries: VecDeque<CachedEntry>,
    total_bytes: usize,
    frame_gen: u64,
    advance_scheduled: bool,
}

static DIAGRAM_CACHE: OnceLock<Mutex<DiagramCache>> = OnceLock::new();

fn cache_lock() -> &'static Mutex<DiagramCache> {
    DIAGRAM_CACHE.get_or_init(|| {
        Mutex::new(DiagramCache {
            entries: VecDeque::with_capacity(CACHE_CAP),
            total_bytes: 0,
            frame_gen: 1,
            advance_scheduled: false,
        })
    })
}

fn drop_all(images: Dropped, cx: &mut App) {
    for image in images {
        crate::editor::image_tab::drop_render_image(image, cx);
    }
}

impl DiagramCache {
    fn evict_prior(&mut self, cutoff: u64, max_len: usize, max_bytes: usize) -> Dropped {
        let mut dropped = Vec::new();
        while self.entries.len() > max_len || self.total_bytes > max_bytes {
            let need_bytes = self.entries.len() <= max_len;
            let pos = self.entries.iter().position(|e| {
                e.1 < cutoff
                    && !matches!(e.2, EntryState::Pending)
                    && (!need_bytes || e.2.byte_size() > 0)
            });
            let Some(pos) = pos else { break };
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.2.byte_size());
                if let Some(img) = old.2.take_image() {
                    dropped.push(img);
                }
            }
        }
        dropped
    }

    fn finish(&mut self, key: CacheKey, out: Result<CachedDiagram, String>) -> Dropped {
        let Some(pos) = self.entries.iter().position(|e| e.0 == key) else {
            return out.ok().map(|d| d.render_image).into_iter().collect();
        };
        let Some(old) = self.entries.remove(pos) else {
            return Vec::new();
        };
        self.total_bytes = self.total_bytes.saturating_sub(old.2.byte_size());
        let mut dropped: Dropped = old.2.take_image().into_iter().collect();
        let new_bytes = out.as_ref().map_or(0, |d| d.byte_size);
        if new_bytes <= MAX_CACHE_BYTES {
            let cap = CACHE_CAP.saturating_sub(1);
            dropped.extend(self.evict_prior(old.1, cap, MAX_CACHE_BYTES - new_bytes));
        }
        let final_out = match out {
            Ok(d) if self.total_bytes.saturating_add(d.byte_size) > MAX_CACHE_BYTES => {
                dropped.push(d.render_image);
                Err(BUDGET_ERR.into())
            }
            other => other,
        };
        let state = EntryState::Ready(final_out);
        self.total_bytes = self.total_bytes.saturating_add(state.byte_size());
        self.entries.push_back(CachedEntry(key, old.1, state));
        dropped
    }

    fn lookup_or_pend(&mut self, key: CacheKey) -> (bool, EntryState, bool, Dropped) {
        let gen_id = self.frame_gen;
        let sched = !std::mem::replace(&mut self.advance_scheduled, true);
        if let Some(idx) = self.entries.iter().position(|e| e.0 == key)
            && let Some(mut entry) = self.entries.remove(idx)
        {
            entry.1 = gen_id;
            let res = entry.2.clone();
            self.entries.push_back(entry);
            return (sched, res, false, Vec::new());
        }
        let dropped = self.evict_prior(gen_id, CACHE_CAP.saturating_sub(1), MAX_CACHE_BYTES);
        if self.entries.len() < MAX_FRAME_CACHE_CAP {
            self.entries
                .push_back(CachedEntry(key, gen_id, EntryState::Pending));
            (sched, EntryState::Pending, true, dropped)
        } else {
            let err = EntryState::Ready(Err(BUDGET_ERR.into()));
            (sched, err, false, dropped)
        }
    }
}

fn advance_frame_gen(cx: &mut App) {
    let dropped = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        let finished = st.frame_gen;
        st.frame_gen = st.frame_gen.wrapping_add(1);
        st.advance_scheduled = false;
        st.evict_prior(finished, CACHE_CAP, MAX_CACHE_BYTES)
    };
    drop_all(dropped, cx);
}

pub(super) fn cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    wb: &Entity<WorkbenchState>,
    cx: &mut App,
) -> EntryState {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    let key = (h.finish(), src.len(), !raw && dark, raw);
    let (sched, result, spawn, dropped) = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.lookup_or_pend(key)
    };
    drop_all(dropped, cx);
    if sched {
        cx.defer(advance_frame_gen);
    }
    if spawn {
        let (svg, owned, weak) = (cx.svg_renderer(), src.to_owned(), wb.downgrade());
        cx.spawn(async move |cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    let d = if raw {
                        render_svg_diagram(&owned)?
                    } else {
                        render_mermaid_svg(&owned, dark)?
                    };
                    let (render_image, byte_size) =
                        rasterize_svg_bytes(&d.svg, d.width, d.height, &svg)?;
                    Ok::<_, String>(CachedDiagram {
                        render_image,
                        width: d.width,
                        height: d.height,
                        byte_size,
                        kind: d.kind,
                    })
                })
                .await;
            cx.update(|cx| {
                let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
                let dropped = st.finish(key, out);
                drop(st);
                drop_all(dropped, cx);
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
    result
}

pub(crate) fn copy_toast(
    text: String,
    toast: &'static str,
    st: Entity<WorkbenchState>,
    cx: &mut App,
) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    st.update(cx, |s, cx| {
        s.push_toast(toast, false);
        cx.notify();
    });
}
