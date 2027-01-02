//! Pure storage-headroom meter projection (`#1425`), aggregated cleanup preview (`#1431`),
//! and state container for `Settings -> Data`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use sage_acp_store::ThreadSummaryCursor;
use sage_workbench_store::{
    ArchivedThreadSummaryItem, CleanupPreview, ExternalStorageBreakdown, QuotaDimension,
    QuotaMeter, QuotaSeverity, StorageHeadroomSnapshot, VerifiedCleanupExport,
};

use super::ui::format_mb;

#[derive(Debug, Clone, PartialEq)]
pub struct QuotaDisplayRow {
    pub dimension: QuotaDimension,
    pub label: String,
    pub detail: String,
    pub ratio: f32,
    pub severity: QuotaSeverity,
    pub is_limiting: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedCleanupPreview {
    pub eligible_chats: u64,
    pub eligible_roots: u64,
    pub skipped_active: u64,
    pub skipped_pinned: u64,
    pub skipped_dirty_or_linked: u64,
    pub skipped_fork_parents: u64,
    pub sessions_freed: u64,
    pub turns_freed: u64,
    pub items_freed: u64,
    pub logical_bytes_freed: u64,
    pub prompt_image_files: u64,
    pub prompt_image_bytes: u64,
    pub reclaimable_mirror_bytes: u64,
    pub reclaimable_blob_bytes: u64,
    pub shared_retained_blob_count: usize,
    pub total_external_bytes: u64,
    pub sqlite_shrink_guaranteed: bool,
    pub freelist_disclosure: &'static str,
}

impl AggregatedCleanupPreview {
    pub fn from_previews(previews: &[CleanupPreview]) -> Self {
        let mut out = Self {
            eligible_chats: 0,
            eligible_roots: 0,
            skipped_active: 0,
            skipped_pinned: 0,
            skipped_dirty_or_linked: 0,
            skipped_fork_parents: 0,
            sessions_freed: 0,
            turns_freed: 0,
            items_freed: 0,
            logical_bytes_freed: 0,
            prompt_image_files: 0,
            prompt_image_bytes: 0,
            reclaimable_mirror_bytes: 0,
            reclaimable_blob_bytes: 0,
            shared_retained_blob_count: 0,
            total_external_bytes: 0,
            sqlite_shrink_guaranteed: false,
            freelist_disclosure: CleanupPreview::default().freelist_disclosure(),
        };
        for p in previews {
            out.eligible_chats = out.eligible_chats.saturating_add(p.eligible_chats);
            out.eligible_roots = out.eligible_roots.saturating_add(p.eligible_roots);
            out.skipped_active = out.skipped_active.saturating_add(p.skipped_active);
            out.skipped_pinned = out.skipped_pinned.saturating_add(p.skipped_pinned);
            out.skipped_dirty_or_linked = out
                .skipped_dirty_or_linked
                .saturating_add(p.skipped_dirty_or_linked);
            out.skipped_fork_parents = out
                .skipped_fork_parents
                .saturating_add(p.skipped_fork_parents);
            out.sessions_freed = out.sessions_freed.saturating_add(p.sessions_freed);
            out.turns_freed = out.turns_freed.saturating_add(p.turns_freed);
            out.items_freed = out.items_freed.saturating_add(p.items_freed);
            // `acp_session_usage.payload_bytes` already includes `item_bytes + fact_bytes`
            // (see `sage-acp-store/src/store/usage.rs`); never add them twice (#1431).
            let session_logical_bytes = p
                .payload_bytes_freed
                .max(p.item_bytes_freed.saturating_add(p.fact_bytes_freed));
            out.logical_bytes_freed = out
                .logical_bytes_freed
                .saturating_add(session_logical_bytes)
                .saturating_add(p.child_snapshot_bytes_freed);
            out.prompt_image_files = out.prompt_image_files.saturating_add(p.prompt_image_files);
            out.prompt_image_bytes = out.prompt_image_bytes.saturating_add(p.prompt_image_bytes);
            out.reclaimable_mirror_bytes = out
                .reclaimable_mirror_bytes
                .saturating_add(p.artifacts.reclaimable_mirror_bytes);
            out.reclaimable_blob_bytes = out
                .reclaimable_blob_bytes
                .saturating_add(p.artifacts.reclaimable_blob_bytes);
            out.shared_retained_blob_count = out
                .shared_retained_blob_count
                .saturating_add(p.artifacts.shared_retained_blob_count);
            out.total_external_bytes = out
                .total_external_bytes
                .saturating_add(p.total_reclaimable_external_bytes());
        }
        out
    }
}

#[derive(Debug, Clone)]
pub(super) struct VerifiedExportSummary {
    pub(super) archive_count: usize,
    pub(super) total_chats: u64,
    pub(super) total_bytes: u64,
    pub(super) first_sha256_prefix: String,
    pub(super) output_dir: String,
}

impl VerifiedExportSummary {
    pub(super) fn from_exports(exports: &[VerifiedCleanupExport], output_dir: String) -> Self {
        let first_sha = exports
            .first()
            .map(|e| e.sha256_hex.chars().take(12).collect())
            .unwrap_or_default();
        Self {
            archive_count: exports.len(),
            total_chats: exports.iter().map(|e| e.exported_chats).sum(),
            total_bytes: exports.iter().map(|e| e.bytes_written).sum(),
            first_sha256_prefix: first_sha,
            output_dir,
        }
    }
}

#[derive(Default)]
pub(super) struct DataStorageState {
    pub(super) headroom: Option<StorageHeadroomSnapshot>,
    pub(super) external: Option<ExternalStorageBreakdown>,
    pub(super) headroom_loading: bool,
    pub(super) external_loading: bool,
    pub(super) headroom_error: Option<String>,
    pub(super) scan_generation: u64,
    pub(super) external_cancel: Option<Arc<AtomicBool>>,
    pub(super) headroom_task: Option<gpui::Task<()>>,
    pub(super) external_task: Option<gpui::Task<()>>,
    pub(super) cleanup_preview: Option<AggregatedCleanupPreview>,
    pub(super) export_busy: bool,
    pub(super) last_export: Option<VerifiedExportSummary>,
    pub(super) export_task: Option<gpui::Task<()>>,
    pub(super) archived_items: Vec<ArchivedThreadSummaryItem>,
    pub(super) archived_cursor: Option<ThreadSummaryCursor>,
    pub(super) archived_total: u64,
    pub(super) archived_loaded: bool,
    pub(super) archived_loading: bool,
    pub(super) archived_load_gen: u64,
    pub(super) archived_load_task: Option<gpui::Task<()>>,
}

pub fn quota_dimension_label(dim: QuotaDimension) -> &'static str {
    match dim {
        QuotaDimension::ProjectChats => "Project chats (tightest)",
        QuotaDimension::ProjectSessions => "Project sessions (tightest)",
        QuotaDimension::ProjectTurns => "Project turns (tightest)",
        QuotaDimension::GlobalChats => "Stored chats (global)",
        QuotaDimension::GlobalSessions => "Sessions (global)",
        QuotaDimension::GlobalTurns => "Turns (global)",
        QuotaDimension::GlobalItems => "Transcript items",
        QuotaDimension::GlobalItemBytes => "Item text storage",
        QuotaDimension::GlobalFacts => "Structured facts",
        QuotaDimension::GlobalFactBytes => "Fact storage",
        QuotaDimension::GlobalSharedPayloadBytes => "Shared payloads",
        QuotaDimension::PhysicalMainDbBytes => "Main database (sage.db)",
        QuotaDimension::PhysicalWalBytes => "WAL journal (sage.db-wal)",
    }
}

fn is_byte_dimension(dim: QuotaDimension) -> bool {
    matches!(
        dim,
        QuotaDimension::GlobalItemBytes
            | QuotaDimension::GlobalFactBytes
            | QuotaDimension::GlobalSharedPayloadBytes
            | QuotaDimension::PhysicalMainDbBytes
            | QuotaDimension::PhysicalWalBytes
    )
}

pub fn format_quota_meter(meter: &QuotaMeter) -> String {
    let pct = meter.utilization_bps as f64 / 100.0;
    if is_byte_dimension(meter.dimension) {
        format!(
            "{} / {} ({} left · {pct:.1}%)",
            format_mb(meter.used),
            format_mb(meter.limit),
            format_mb(meter.remaining)
        )
    } else {
        format!(
            "{} / {} ({} left · {pct:.1}%)",
            meter.used, meter.limit, meter.remaining
        )
    }
}

/// Builds display rows highlighting the tightest limiting quota (`#1425`).
pub fn build_storage_headroom_rows(snapshot: &StorageHeadroomSnapshot) -> Vec<QuotaDisplayRow> {
    let limiting = &snapshot.limiting_quota;
    snapshot
        .meters
        .iter()
        .map(|meter| {
            let base = quota_dimension_label(meter.dimension);
            let label = match &meter.project_name {
                Some(name) if !name.is_empty() => format!("{base} · {name}"),
                _ => base.to_owned(),
            };
            let is_limiting =
                meter.dimension == limiting.dimension && meter.project_id == limiting.project_id;
            QuotaDisplayRow {
                dimension: meter.dimension,
                label,
                detail: format_quota_meter(meter),
                ratio: (meter.utilization_bps as f32 / 10_000.0).clamp(0.0, 1.0),
                severity: meter.severity,
                is_limiting,
            }
        })
        .collect()
}

pub fn severity_label(severity: QuotaSeverity) -> &'static str {
    match severity {
        QuotaSeverity::Healthy => "Healthy",
        QuotaSeverity::Warning => "Warning",
        QuotaSeverity::Critical => "Critical",
        QuotaSeverity::Full => "Limit reached",
    }
}
