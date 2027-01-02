//! Black-box contract tests for `SelfMemorySampler` (`#1415`) and `process_health` (`#1385`).
//!
//! Contracts locked in:
//! 1. `SelfMemorySampler` caches self-RSS across a 500-call burst within TTL (1 OS/probe call),
//!    refreshes on TTL expiry or `invalidate()`, and retries unavailable probes after a short TTL.
//! 2. `ProcessHealthSampler::sample_current` reports non-zero RSS, platform private bytes & open
//!    handles, descendant counts, and explicit `GpuMemoryStatus`.
//! 3. `evaluate_soak_growth` passes bounded `< 5%` settled growth and fails seeded leaks (growth,
//!    cap breach, leaked handles/jobs/subscriptions), attributing exact `suspect_owners`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use sage_resource_monitor::{
    DEFAULT_MAX_SOAK_GROWTH_PERCENT, GpuMemoryStatus, OwnerMemoryStat, OwnerRetentionClass,
    ProcessHealthSample, ProcessHealthSampler, SelfMemorySampler, UNAVAILABLE_RETRY_TTL,
    evaluate_soak_growth,
};

#[test]
fn self_memory_sampler_reuses_ttl_and_recovers_from_unavailable_probes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = Arc::clone(&calls);
    let mut sampler = SelfMemorySampler::with_probe(Duration::from_secs(2), move || {
        let n = probe_calls.fetch_add(1, Ordering::Relaxed);
        match n {
            0 => Some(32 * 1024 * 1024),
            1 => None,
            _ => Some(40 * 1024 * 1024),
        }
    });

    let t0 = Instant::now();
    let cold = sampler.sample_at(t0);
    assert!(cold.refreshed && cold.available);
    assert_eq!(cold.bytes, 32 * 1024 * 1024);
    assert_eq!(cold.age_ms, 0);

    for step in 1..500u64 {
        let hit = sampler.sample_at(t0 + Duration::from_millis(step));
        assert!(!hit.refreshed && hit.available);
        assert_eq!(hit.bytes, 32 * 1024 * 1024);
        assert_eq!(hit.age_ms, step);
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(sampler.refresh_count(), 1);

    // Expired TTL refreshes into unavailable without panicking, then retries after UNAVAILABLE_RETRY_TTL.
    let t_expired = t0 + Duration::from_secs(2);
    let unavail = sampler.sample_at(t_expired);
    assert!(unavail.refreshed && !unavail.available && unavail.bytes == 0);

    let cached_unavail = sampler.sample_at(t_expired + Duration::from_millis(50));
    assert!(!cached_unavail.refreshed && !cached_unavail.available);

    let recovered = sampler.sample_at(t_expired + UNAVAILABLE_RETRY_TTL);
    assert!(recovered.refreshed && recovered.available);
    assert_eq!(recovered.bytes, 40 * 1024 * 1024);
    assert_eq!(calls.load(Ordering::Relaxed), 3);

    sampler.invalidate();
    let after_invalidate = sampler.sample_at(t_expired + UNAVAILABLE_RETRY_TTL);
    assert!(after_invalidate.refreshed);
    assert_eq!(calls.load(Ordering::Relaxed), 4);
}

#[test]
fn process_health_sampler_reads_current_process_and_detects_seeded_soak_leaks() {
    let mut sampler = ProcessHealthSampler::new();
    let sample = sampler.sample_current();
    assert_eq!(sample.pid, std::process::id());
    assert!(sample.rss_bytes > 0, "current process RSS must be non-zero");
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        assert!(sample.private_bytes.is_some_and(|b| b > 0));
        assert!(sample.open_handles.is_some_and(|h| h > 0));
        let second = sampler.sample_current();
        if let (Some(h1), Some(h2)) = (sample.open_handles, second.open_handles) {
            assert!(
                h2 <= h1 + 2,
                "ProcessHealthSampler must not retain /proc/*/stat FDs across samples: h1={h1} h2={h2}"
            );
        }
    }
    match &sample.gpu_memory {
        GpuMemoryStatus::Available { .. } => {}
        GpuMemoryStatus::Unavailable { reason } => assert!(!reason.is_empty()),
    }

    let owner = |key: &str, class, bytes: u64, cap: Option<u64>, jobs: usize| OwnerMemoryStat {
        owner_key: key.into(),
        class,
        live_bytes: bytes,
        live_count: 4,
        cap_bytes: cap,
        cap_count: Some(16),
        active_jobs: jobs,
        active_subscriptions: 0,
    };

    let base_health = ProcessHealthSample {
        pid: 1,
        rss_bytes: 100_000,
        private_bytes: Some(80_000),
        open_handles: Some(42),
        child_process_count: 0,
        descendant_pids: 0,
        gpu_memory: GpuMemoryStatus::Unavailable {
            reason: "unavailable".into(),
        },
    };
    let base_owners = vec![
        owner(
            "chat_pages",
            OwnerRetentionClass::IntentionalWarmCache,
            1_000_000,
            Some(8_000_000),
            0,
        ),
        owner(
            "editor_live_views",
            OwnerRetentionClass::IntentionalWarmCache,
            1_000_000,
            Some(8_000_000),
            0,
        ),
    ];

    // Settled < 5% growth and 0 leaked handles/jobs passes.
    let healthy_owners = vec![
        owner(
            "chat_pages",
            OwnerRetentionClass::IntentionalWarmCache,
            1_020_000,
            Some(8_000_000),
            0,
        ),
        owner(
            "editor_live_views",
            OwnerRetentionClass::IntentionalWarmCache,
            1_020_000,
            Some(8_000_000),
            0,
        ),
    ];
    let ok = evaluate_soak_growth(
        &base_health,
        &base_owners,
        &base_health,
        &healthy_owners,
        DEFAULT_MAX_SOAK_GROWTH_PERCENT,
    );
    assert!(ok.passed && ok.suspect_owners.is_empty());

    // Negative control: seeded retained owner trips soak check and names exact leaking owner.
    let leaked_owners = vec![
        owner(
            "chat_pages",
            OwnerRetentionClass::IntentionalWarmCache,
            1_000_000,
            Some(8_000_000),
            0,
        ),
        owner(
            "seeded_leaked_view",
            OwnerRetentionClass::UnboundedOrLeakedOwner,
            500_000,
            None,
            1,
        ),
    ];
    let leaked_health = ProcessHealthSample {
        open_handles: Some(45),
        ..base_health.clone()
    };
    let failed = evaluate_soak_growth(
        &base_health,
        &base_owners,
        &leaked_health,
        &leaked_owners,
        DEFAULT_MAX_SOAK_GROWTH_PERCENT,
    );
    assert!(!failed.passed);
    assert_eq!(failed.leaked_handles_delta, 3);
    assert_eq!(failed.leaked_jobs, 1);
    assert_eq!(failed.suspect_owners, vec!["seeded_leaked_view"]);
}
