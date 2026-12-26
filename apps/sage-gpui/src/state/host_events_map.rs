//! Pure `HostEvent` -> `BackendEvent` mapping and wire quota DTO conversion.

use sage_db::provider_usage::{
    HarnessQuotaSummary, ProviderSpendSummary, ProviderUsageSummary, QuotaWindowSummary,
    SpendWindowTotals,
};
use sage_host_protocol::event::HostEvent;

use crate::runtime::{BackendEvent, wire_to_artifacts_notice};

pub(super) fn is_host_only_event(event: &HostEvent) -> bool {
    matches!(
        event,
        HostEvent::OpenExternalUrl { .. }
            | HostEvent::RemotePortsChanged { .. }
            | HostEvent::TerminalEnded { .. }
            | HostEvent::BrowserMcpCommand { .. }
            | HostEvent::BrowserTabLifecycle { .. }
            | HostEvent::HostShuttingDown { .. }
    )
}

pub(super) fn map_host_event_to_backend(event: HostEvent) -> Option<BackendEvent> {
    match event {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
        } => Some(BackendEvent::ProjectionChanged {
            project_id,
            chat_id,
        }),
        HostEvent::ArtifactsChanged {
            project_id,
            chat_id,
        } => Some(BackendEvent::ArtifactsChanged {
            project_id,
            chat_id,
        }),
        HostEvent::ArtifactsNotice(notice) => Some(BackendEvent::ArtifactsNotice(
            wire_to_artifacts_notice(notice),
        )),
        HostEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        } => Some(BackendEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        }),
        HostEvent::OpenRequestsChanged => Some(BackendEvent::OpenRequestsChanged),
        HostEvent::HarnessesUpdated => Some(BackendEvent::HarnessesUpdated),
        HostEvent::HarnessRefreshFinished { error } => {
            Some(BackendEvent::HarnessRefreshFinished { error })
        }
        HostEvent::HarnessModelsReady { harness_id, models } => {
            Some(BackendEvent::HarnessModelsReady { harness_id, models })
        }
        HostEvent::CommandsChanged => Some(BackendEvent::CommandsChanged),
        HostEvent::PinnedAppsChanged => Some(BackendEvent::PinnedAppsChanged),
        HostEvent::RepoStateChanged { project_id } => {
            Some(BackendEvent::RepoStateChanged { project_id })
        }
        HostEvent::QuotaUpdated(wire) => usage_from_wire(wire).map(BackendEvent::QuotaUpdated),
        HostEvent::QuotaProbeFinished { summary, error } => {
            Some(BackendEvent::QuotaProbeFinished {
                summary: summary.and_then(usage_from_wire),
                error,
            })
        }
        HostEvent::SteerAccepted { chat_id, queue_id } => {
            Some(BackendEvent::SteerAccepted { chat_id, queue_id })
        }
        HostEvent::SteerFallback { chat_id, queue_id } => {
            Some(BackendEvent::SteerFallback { chat_id, queue_id })
        }
        HostEvent::SendFailed {
            chat_id,
            prompt,
            error,
        } => Some(BackendEvent::SendFailed {
            chat_id,
            prompt,
            error,
        }),
        HostEvent::Toast { message, is_error } => Some(BackendEvent::Toast { message, is_error }),
        HostEvent::Resync => Some(BackendEvent::Resync),
        _ => None,
    }
}

fn usage_from_wire(
    wire: sage_host_protocol::event::ProviderUsageSummaryDto,
) -> Option<ProviderUsageSummary> {
    let map_totals = |t: sage_host_protocol::event::SpendTotalsDto| SpendWindowTotals {
        input_tokens: t.input_tokens,
        output_tokens: t.output_tokens,
        cache_read_tokens: t.cache_read_tokens,
        cache_write_tokens: t.cache_write_tokens,
        total_tokens: t.total_tokens,
        cost_usd: t.cost_usd,
        turn_count: t.turn_count,
    };
    Some(ProviderUsageSummary {
        quotas: wire
            .quotas
            .into_iter()
            .map(|q| HarnessQuotaSummary {
                harness_id: q.harness_id,
                plan: q.plan,
                limit_reached: q.limit_reached,
                remaining_credits: q.remaining_credits,
                updated_at_ms: q.updated_at_ms,
                windows: q
                    .windows
                    .into_iter()
                    .map(|w| QuotaWindowSummary {
                        label: w.label,
                        window_minutes: w.window_minutes,
                        used_percent: w.used_percent,
                        resets_at_ms: w.resets_at_ms,
                        updated_at_ms: w.updated_at_ms,
                    })
                    .collect(),
            })
            .collect(),
        providers: wire
            .providers
            .into_iter()
            .map(|p| ProviderSpendSummary {
                provider_id: p.provider_id,
                label: p.label,
                harnesses: p.harnesses,
                day: map_totals(p.day),
                week: map_totals(p.week),
                daily_usd_cap: p.daily_usd_cap,
                weekly_usd_cap: p.weekly_usd_cap,
                last_recorded_at_ms: p.last_recorded_at_ms,
            })
            .collect(),
        updated_at_ms: wire.updated_at_ms,
    })
}
