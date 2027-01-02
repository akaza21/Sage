//! Single-worker 1-executing + 1-replacement stage driver and 32 MiB store commit (`#1390`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::App;
use sage_core::sync::lock;

use super::super::card::{MAX_CACHE_BYTES, diagram_cache_bytes, drop_all, evict_inline_to_budget};
use super::super::raster::{CachedDiagram, ViewportDrawing};
use super::{PendingViewportJob, StageKey, VIEWPORT_POOL, ViewportRasterPool};

pub(super) fn drive_stage_worker(
    stage_id: String,
    first_job: PendingViewportJob,
    live_generation: Arc<AtomicU64>,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let mut current = first_job;
        loop {
            let drawing = ViewportDrawing {
                source: current.source,
                id: current.want.0,
                spec: current.spec,
                waits: current.waits,
                generation: current.generation,
                live_generation: Arc::clone(&live_generation),
            };
            let result = drawing.draw(cx).await;
            let next_job = cx.update(|cx| {
                match result {
                    Some(diagram) => {
                        if let Some(installed) = store(
                            current.want,
                            current.generation,
                            &live_generation,
                            diagram,
                            cx,
                        ) {
                            (current.on_ready)(installed, cx);
                        } else {
                            let mut pool = lock(&VIEWPORT_POOL);
                            pool.stale_installs_prevented =
                                pool.stale_installs_prevented.saturating_add(1);
                        }
                    }
                    None => {
                        let mut pool = lock(&VIEWPORT_POOL);
                        pool.jobs_cancelled = pool.jobs_cancelled.saturating_add(1);
                    }
                }
                let mut pool = lock(&VIEWPORT_POOL);
                if let Some(entry) = pool.entries.iter_mut().find(|e| {
                    e.stage_id == stage_id && Arc::ptr_eq(&e.generation, &live_generation)
                }) {
                    if let Some(next) = entry.replacement.take() {
                        pool.jobs_started = pool.jobs_started.saturating_add(1);
                        return Some(next);
                    }
                    entry.in_flight = false;
                }
                None
            });
            match next_job {
                Some(job) => current = job,
                None => break,
            }
        }
    })
    .detach();
}

fn store(
    want: StageKey,
    generation: u64,
    live_generation: &Arc<AtomicU64>,
    diagram: CachedDiagram,
    cx: &mut App,
) -> Option<CachedDiagram> {
    let find = |pool: &ViewportRasterPool| {
        let mut entries = pool.entries.iter();
        entries.position(|entry| {
            Arc::ptr_eq(&entry.generation, live_generation)
                && entry.generation.load(Ordering::Acquire) == generation
        })
    };
    let other_bytes = {
        let pool = lock(&VIEWPORT_POOL);
        let own = find(&pool).map_or(0, |at| pool.entries[at].bytes());
        pool.total_bytes() - own
    };
    let room = MAX_CACHE_BYTES.saturating_sub(other_bytes + diagram.byte_size);
    evict_inline_to_budget(room, want.0, cx);

    let mut pool = lock(&VIEWPORT_POOL);
    let room = MAX_CACHE_BYTES.checked_sub(diagram_cache_bytes() + diagram.byte_size);
    let place = room.and_then(|room| {
        let own = &pool.entries[find(&pool)?];
        Some((own.stage_id.clone(), room + own.bytes()))
    });
    let mut dropped = Vec::new();
    let mut stored = false;
    if let Some((stage_id, room)) = place {
        dropped = pool.make_room(&stage_id, room);
        stored = pool.total_bytes() <= room;
    }
    let (installed, unused) = match find(&pool).filter(|_| stored) {
        Some(at) => {
            let ret = diagram.clone();
            let old = pool.entries[at]
                .drawn
                .replace((want, diagram))
                .map(|(_, old)| old);
            (Some(ret), old)
        }
        None => (None, Some(diagram)),
    };
    pool.share_bytes();
    drop(pool);
    dropped.extend(unused.map(|diagram| diagram.render_image));
    drop_all(dropped, cx);
    installed
}
