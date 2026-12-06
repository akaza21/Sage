use super::{MAX_REPORTED_PROCESSES, RawProcessInfo, ResourceMonitor, select_tracked_tree};
use crate::types::ProcessCategory;

fn raw(pid: u32, parent: Option<u32>, start: u64) -> RawProcessInfo {
    RawProcessInfo {
        pid,
        parent_pid: parent,
        start_time_secs: start,
        name: format!("p{pid}"),
        cpu_percent: 0.0,
        rss_bytes: 0,
        read_total: 0,
        write_total: 0,
    }
}

fn pids(tree: &[(RawProcessInfo, u16)]) -> Vec<(u32, u16)> {
    tree.iter().map(|(p, d)| (p.pid, *d)).collect()
}

#[test]
fn walks_depth_first_pre_order() {
    let all = [
        raw(5, Some(2), 10),
        raw(2, Some(1), 10),
        raw(3, Some(1), 10),
        raw(4, Some(2), 11),
        raw(9, None, 1),
    ];
    assert_eq!(
        pids(&select_tracked_tree(
            1,
            &[vec![raw(1, None, 10)], all.to_vec()].concat()
        )),
        [(1, 0), (2, 1), (4, 2), (5, 2), (3, 1)]
    );
}

#[test]
fn rejects_children_older_than_parent() {
    let all = [raw(1, None, 100), raw(2, Some(1), 99), raw(3, Some(1), 100)];
    assert_eq!(pids(&select_tracked_tree(1, &all)), [(1, 0), (3, 1)]);
}

#[test]
fn caps_retained_processes_and_survives_cycles() {
    let mut all = vec![raw(1, None, 1)];
    all.extend((2..400).map(|pid| raw(pid, Some(1), 1)));
    assert_eq!(select_tracked_tree(1, &all).len(), MAX_REPORTED_PROCESSES);
    let cycle = [raw(1, Some(2), 1), raw(2, Some(1), 1)];
    assert_eq!(select_tracked_tree(1, &cycle).len(), 2);
    assert!(select_tracked_tree(7, &cycle).is_empty());
}

#[test]
fn live_sample_reports_root_as_app_and_inactive_release() {
    let monitor = ResourceMonitor::new();
    monitor.set_active(true);
    let snapshot = monitor.sample();
    let root = snapshot
        .processes
        .iter()
        .find(|p| p.pid == std::process::id())
        .unwrap();
    assert_eq!(root.category, ProcessCategory::App);
    assert!(root.rss_bytes > 0);
    assert_eq!(root.depth, 0);
    assert!(snapshot.active);
    assert!(snapshot.processes.len() <= MAX_REPORTED_PROCESSES);
    assert!(
        snapshot
            .processes
            .iter()
            .all(|p| p.command.chars().count() <= 240)
    );
    let second = monitor.sample();
    assert!(second.sampling_interval_ms >= 1);
    assert_eq!(
        monitor
            .query_history(0)
            .buckets
            .iter()
            .map(|b| b.sample_count)
            .sum::<usize>(),
        2
    );
    assert!(monitor.lock().cpu_system.is_some());
    monitor.set_active(false);
    let state = monitor.lock();
    assert!(state.cpu_system.is_none() && state.tracked.is_empty());
}

#[test]
fn exits_and_starts_are_counted_after_warm_up() {
    let monitor = ResourceMonitor::new();
    monitor.sample();
    let mut state = monitor.lock();
    state.tracked.insert(
        "999999:1000".to_owned(),
        super::Tracked {
            read_total: 0,
            write_total: 0,
            cpu_ms: 0.0,
            mask: 0b0011,
        },
    );
    drop(state);
    let snapshot = monitor.sample();
    assert_eq!(snapshot.all.process_exits, 1);
    assert_eq!(snapshot.app_and_agents.process_exits, 1);
    assert_eq!(snapshot.webview.process_exits, 0);
}
