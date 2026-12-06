use super::{History, HistoryProcess, HistorySample, MAX_HISTORY_SAMPLES};
use crate::types::ProcessCategory;

fn process(key: &str, cpu: f64) -> HistoryProcess {
    HistoryProcess {
        identity_key: key.to_owned(),
        pid: 1,
        name: key.to_owned(),
        category: ProcessCategory::AppChild,
        harness_group: None,
        cpu_percent: cpu,
        rss_bytes: 10,
        io_read: 0,
        io_write: 0,
    }
}

fn sample(at_ms: u64, cpu: f64, processes: Vec<HistoryProcess>) -> HistorySample {
    HistorySample {
        at_ms,
        interval_ms: 2000,
        cpu_percent: cpu,
        rss_bytes: 100,
        io_read: 5,
        io_write: 1,
        processes,
    }
}

#[test]
fn evicts_oldest_beyond_bound() {
    let mut history = History::default();
    for i in 0..(MAX_HISTORY_SAMPLES as u64 + 25) {
        history.push(sample(i * 2000, 1.0, vec![]));
    }
    assert_eq!(history.len(), MAX_HISTORY_SAMPLES);
}

#[test]
fn buckets_and_presets() {
    let mut history = History::default();
    for i in 0..10u64 {
        history.push(sample(1_000_000 + i * 2000, i as f64, vec![]));
    }
    let response = history.query(300_000);
    assert_eq!((response.window_ms, response.bucket_ms), (300_000, 15_000));
    let total: usize = response.buckets.iter().map(|b| b.sample_count).sum();
    assert_eq!(total, 10);
    let first = &response.buckets[0];
    assert!(first.max_cpu_percent >= first.avg_cpu_percent);
    assert_eq!(history.query(0).window_ms, 900_000);
    assert_eq!(history.query(1_000_000).bucket_ms, 60_000);
    assert_eq!(history.query(u64::MAX).window_ms, 3_600_000);
}

#[test]
fn old_samples_fall_out_of_window_and_top_ranks_by_activity() {
    let mut history = History::default();
    history.push(sample(0, 99.0, vec![process("old", 99.0)]));
    history.push(sample(
        1_000_000,
        5.0,
        vec![process("busy", 80.0), process("idle", 1.0)],
    ));
    let response = history.query(300_000);
    assert_eq!(
        response
            .buckets
            .iter()
            .map(|b| b.sample_count)
            .sum::<usize>(),
        1
    );
    let names: Vec<&str> = response
        .top_processes
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["busy", "idle"]);
}
