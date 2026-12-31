//! Read-only memory & scheduler telemetry for Mermaid/SVG viewport rasters (`#1385`, `#1390`).

use gpui::App;
use sage_core::sync::lock;
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

use super::super::card::{MAX_CACHE_BYTES, diagram_cache_bytes, inline_diagram_count};
use super::super::raster::queued_raster_buffer_bytes;
use super::super::viewport_raster::parsed_svg_tree_bytes;
use super::{MAX_VIEWPORT_POOL_ENTRIES, VIEWPORT_POOL};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RasterMemoryStats {
    pub queued_buffer_bytes: usize,
    pub parsed_tree_bytes: usize,
    pub viewport_texture_bytes: usize,
    pub inline_texture_bytes: usize,
    pub stage_entries: usize,
    pub active_jobs: usize,
    pub queued_replacements: usize,
    pub jobs_started: u64,
    pub jobs_replaced: u64,
    pub jobs_cancelled: u64,
    pub stale_installs_prevented: u64,
}

pub fn viewport_raster_memory_stats(_cx: &App) -> RasterMemoryStats {
    let pool = lock(&VIEWPORT_POOL);
    let active_jobs = pool.entries.iter().filter(|e| e.in_flight).count();
    let queued_replacements = pool
        .entries
        .iter()
        .filter(|e| e.replacement.is_some())
        .count();
    RasterMemoryStats {
        queued_buffer_bytes: queued_raster_buffer_bytes(),
        parsed_tree_bytes: parsed_svg_tree_bytes(),
        viewport_texture_bytes: pool.total_bytes(),
        inline_texture_bytes: diagram_cache_bytes(),
        stage_entries: pool.entries.len(),
        active_jobs,
        queued_replacements,
        jobs_started: pool.jobs_started,
        jobs_replaced: pool.jobs_replaced,
        jobs_cancelled: pool.jobs_cancelled,
        stale_installs_prevented: pool.stale_installs_prevented,
    }
}

pub fn viewport_raster_memory_stat(cx: &App) -> OwnerMemoryStat {
    let stats = viewport_raster_memory_stats(cx);
    let live_bytes = stats
        .viewport_texture_bytes
        .saturating_add(stats.inline_texture_bytes)
        .saturating_add(stats.parsed_tree_bytes)
        .saturating_add(stats.queued_buffer_bytes);
    let subs = lock(&VIEWPORT_POOL).observed_workbenches.len();
    OwnerMemoryStat {
        owner_key: "mermaid.viewport_pool".to_owned(),
        class: OwnerRetentionClass::IntentionalWarmCache,
        live_bytes: live_bytes as u64,
        live_count: stats.stage_entries.saturating_add(inline_diagram_count()),
        cap_bytes: Some(MAX_CACHE_BYTES as u64),
        cap_count: Some(MAX_VIEWPORT_POOL_ENTRIES),
        active_jobs: stats.active_jobs.saturating_add(stats.queued_replacements),
        active_subscriptions: subs,
    }
}

pub fn reset_viewport_raster_counters() {
    let mut pool = lock(&VIEWPORT_POOL);
    pool.jobs_started = 0;
    pool.jobs_replaced = 0;
    pool.jobs_cancelled = 0;
    pool.stale_installs_prevented = 0;
}
