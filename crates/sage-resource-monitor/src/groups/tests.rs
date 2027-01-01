use super::{GroupAcc, ProcTick, membership};
use crate::types::ProcessCategory::*;

fn tick(mask: u8, cpu: f64, rss: u64, read: u64) -> ProcTick {
    ProcTick {
        mask,
        cpu_percent: cpu,
        cpu_delta_ms: cpu / 100.0 * 2000.0,
        rss,
        unique_memory: rss / 2,
        read_delta: read,
        write_delta: 0,
        elapsed_secs: 2.0,
    }
}

#[test]
fn membership_masks() {
    assert_eq!(membership(App, None), 0b0011);
    assert_eq!(membership(Harness, Some("claude")), 0b0111);
    assert_eq!(membership(AppChild, Some("codex")), 0b0111);
    assert_eq!(membership(WebviewGpu, None), 0b1001);
}

#[test]
fn fold_computes_rates_peaks_and_totals() {
    let mut acc = GroupAcc::default();
    let first = acc.fold(1, &[tick(1, 50.0, 1000, 4000), tick(2, 10.0, 9, 9)]);
    assert_eq!(first.process_count, 1);
    assert_eq!(first.io_read_bytes_per_second, 2000.0);
    assert_eq!(first.observed_cpu_time_ms, 1000);
    let second = acc.fold(1, &[tick(1, 0.0, 400, 1000)]);
    assert_eq!(second.peak_rss_bytes, 1000);
    assert_eq!(second.current_rss_bytes, 400);
    assert_eq!(second.peak_memory_bytes, 500);
    assert_eq!(second.current_memory_bytes, 200);
    assert_eq!(second.io_read_bytes_total, 5000);
    let empty = acc.fold(8, &[]);
    assert_eq!(empty.process_count, 0);
    assert!(!empty.current_cpu_percent.is_sign_negative());
    assert_eq!(empty.current_cpu_percent.to_bits(), 0.0_f64.to_bits());
}
