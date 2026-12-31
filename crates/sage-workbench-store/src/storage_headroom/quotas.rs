//! Pure quota meter and limiting-quota calculation types for `#1425`.

use sage_core::limits::LIMITS;
use sage_db::physical_storage::PhysicalDbSnapshot;

use super::ProjectStorageHeadroom;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuotaSeverity {
    Healthy,
    Warning,
    Critical,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuotaDimension {
    ProjectChats,
    ProjectSessions,
    ProjectTurns,
    GlobalChats,
    GlobalSessions,
    GlobalTurns,
    GlobalItems,
    GlobalItemBytes,
    GlobalFacts,
    GlobalFactBytes,
    GlobalSharedPayloadBytes,
    PhysicalMainDbBytes,
    PhysicalWalBytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaMeter {
    pub dimension: QuotaDimension,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub used: u64,
    pub limit: u64,
    pub remaining: u64,
    /// Utilization in basis points (`0..=10_000+`, where `10_000` is `100.00%`).
    pub utilization_bps: u32,
    pub severity: QuotaSeverity,
}

impl QuotaMeter {
    pub(crate) fn compute(
        dimension: QuotaDimension,
        project_id: Option<String>,
        project_name: Option<String>,
        used: u64,
        limit: u64,
    ) -> Self {
        let remaining = limit.saturating_sub(used);
        let utilization_bps = if limit == 0 {
            if used == 0 { 0 } else { 10_000 }
        } else {
            let scaled = (u128::from(used).saturating_mul(10_000)) / u128::from(limit);
            u32::try_from(scaled.min(u128::from(u32::MAX))).unwrap_or(u32::MAX)
        };
        let severity = if limit > 0 && used >= limit {
            QuotaSeverity::Full
        } else if utilization_bps >= 9_500 {
            QuotaSeverity::Critical
        } else if utilization_bps >= 8_000 {
            QuotaSeverity::Warning
        } else {
            QuotaSeverity::Healthy
        };
        Self {
            dimension,
            project_id,
            project_name,
            used,
            limit,
            remaining,
            utilization_bps,
            severity,
        }
    }
}

pub(super) struct GlobalUsageTotals {
    pub total_chats: u64,
    pub sessions: u64,
    pub turns: u64,
    pub items: u64,
    pub item_bytes: u64,
    pub facts: u64,
    pub fact_bytes: u64,
    pub shared_payload_bytes: u64,
}

pub(super) fn build_meters(
    projects: &[ProjectStorageHeadroom],
    totals: &GlobalUsageTotals,
    physical: PhysicalDbSnapshot,
) -> Vec<QuotaMeter> {
    let limits = &LIMITS.durable;
    let mut meters = Vec::with_capacity(13);

    if let Some(tightest) = projects
        .iter()
        .max_by_key(|p| (p.total_chats, std::cmp::Reverse(p.project_id.as_str())))
    {
        meters.push(QuotaMeter::compute(
            QuotaDimension::ProjectChats,
            Some(tightest.project_id.clone()),
            Some(tightest.project_name.clone()),
            tightest.total_chats,
            tightest.chat_limit,
        ));
    }
    if let Some(tightest) = projects
        .iter()
        .max_by_key(|p| (p.sessions, std::cmp::Reverse(p.project_id.as_str())))
    {
        meters.push(QuotaMeter::compute(
            QuotaDimension::ProjectSessions,
            Some(tightest.project_id.clone()),
            Some(tightest.project_name.clone()),
            tightest.sessions,
            tightest.session_limit,
        ));
    }
    if let Some(tightest) = projects
        .iter()
        .max_by_key(|p| (p.turns, std::cmp::Reverse(p.project_id.as_str())))
    {
        meters.push(QuotaMeter::compute(
            QuotaDimension::ProjectTurns,
            Some(tightest.project_id.clone()),
            Some(tightest.project_name.clone()),
            tightest.turns,
            tightest.turn_limit,
        ));
    }

    for (dimension, used, limit) in [
        (
            QuotaDimension::GlobalChats,
            totals.total_chats,
            limits.chats_global,
        ),
        (
            QuotaDimension::GlobalSessions,
            totals.sessions,
            limits.sessions_global,
        ),
        (
            QuotaDimension::GlobalTurns,
            totals.turns,
            limits.turns_global,
        ),
        (
            QuotaDimension::GlobalItems,
            totals.items,
            limits.items_global,
        ),
        (
            QuotaDimension::GlobalItemBytes,
            totals.item_bytes,
            limits.item_bytes_global,
        ),
        (
            QuotaDimension::GlobalFacts,
            totals.facts,
            limits.facts_global,
        ),
        (
            QuotaDimension::GlobalFactBytes,
            totals.fact_bytes,
            limits.fact_bytes_global,
        ),
        (
            QuotaDimension::GlobalSharedPayloadBytes,
            totals.shared_payload_bytes,
            limits.shared_payload_bytes_global,
        ),
        (
            QuotaDimension::PhysicalMainDbBytes,
            physical.main_file_bytes,
            physical.main_limit_bytes,
        ),
        (
            QuotaDimension::PhysicalWalBytes,
            physical.wal_file_bytes,
            physical.wal_hard_bytes,
        ),
    ] {
        meters.push(QuotaMeter::compute(dimension, None, None, used, limit));
    }
    meters
}

pub(super) fn select_limiting_quota(meters: &[QuotaMeter]) -> QuotaMeter {
    meters
        .iter()
        .max_by(|a, b| {
            let lhs = u128::from(a.used).saturating_mul(u128::from(b.limit.max(1)));
            let rhs = u128::from(b.used).saturating_mul(u128::from(a.limit.max(1)));
            lhs.cmp(&rhs)
                .then_with(|| a.severity.cmp(&b.severity))
                .then_with(|| b.dimension.cmp(&a.dimension))
        })
        .cloned()
        .unwrap_or_else(|| {
            QuotaMeter::compute(
                QuotaDimension::GlobalChats,
                None,
                None,
                0,
                LIMITS.durable.chats_global,
            )
        })
}
