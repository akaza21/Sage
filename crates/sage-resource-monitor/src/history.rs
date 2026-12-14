use crate::groups::normalize_cpu_percent;
use crate::types::{
    ProcessCategory, ResourceHistoryBucket, ResourceHistoryResponse, ResourceTopProcess,
};
use std::collections::{HashMap, VecDeque};

pub(crate) const MAX_HISTORY_SAMPLES: usize = 1_800;
const TOP_PROCESSES: usize = 10;
const PRESETS: [(u64, u64); 4] = [
    (300_000, 15_000),
    (900_000, 30_000),
    (1_800_000, 60_000),
    (3_600_000, 120_000),
];

#[derive(Clone)]
pub(crate) struct HistoryProcess {
    pub(crate) identity_key: String,
    pub(crate) pid: u32,
    pub(crate) name: String,
    pub(crate) category: ProcessCategory,
    pub(crate) harness_group: Option<String>,
    pub(crate) cpu_percent: f64,
    pub(crate) rss_bytes: u64,
    pub(crate) io_read: u64,
    pub(crate) io_write: u64,
}

#[derive(Clone)]
pub(crate) struct HistorySample {
    pub(crate) at_ms: u64,
    pub(crate) interval_ms: u64,
    pub(crate) cpu_percent: f64,
    pub(crate) rss_bytes: u64,
    pub(crate) io_read: u64,
    pub(crate) io_write: u64,
    pub(crate) processes: Vec<HistoryProcess>,
}

#[derive(Default)]
pub(crate) struct History {
    samples: VecDeque<HistorySample>,
}

pub(crate) fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn preset(window_ms: u64) -> (u64, u64) {
    match window_ms {
        0 => PRESETS[1],
        ms => PRESETS
            .iter()
            .copied()
            .find(|(window, _)| ms <= *window)
            .unwrap_or(PRESETS[3]),
    }
}

impl History {
    pub(crate) fn push(&mut self, sample: HistorySample) {
        if self.samples.len() >= MAX_HISTORY_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn query(&self, window_ms: u64) -> ResourceHistoryResponse {
        let (window_ms, bucket_ms) = preset(window_ms);
        let end = self.samples.back().map_or(0, |sample| sample.at_ms);
        let start = end.saturating_sub(window_ms);
        let in_window: Vec<&HistorySample> = self
            .samples
            .iter()
            .filter(|sample| sample.at_ms >= start)
            .collect();
        ResourceHistoryResponse {
            window_ms,
            bucket_ms,
            buckets: buckets(&in_window, start, bucket_ms),
            top_processes: top_processes(&in_window),
        }
    }
}

fn buckets(samples: &[&HistorySample], start: u64, bucket_ms: u64) -> Vec<ResourceHistoryBucket> {
    let mut groups: Vec<(u64, Vec<&HistorySample>)> = Vec::new();
    for sample in samples {
        let index = (sample.at_ms - start) / bucket_ms;
        match groups.last_mut() {
            Some((last, members)) if *last == index => members.push(sample),
            _ => groups.push((index, vec![sample])),
        }
    }
    groups
        .into_iter()
        .map(|(index, members)| {
            let count = members.len();
            let cpu = members.iter().map(|sample| sample.cpu_percent);
            let rss = members.iter().map(|sample| sample.rss_bytes);
            ResourceHistoryBucket {
                bucket_start_ms: start + index * bucket_ms,
                bucket_end_ms: start + (index + 1) * bucket_ms,
                sample_count: count,
                avg_cpu_percent: normalize_cpu_percent(cpu.clone().sum::<f64>() / count as f64),
                max_cpu_percent: normalize_cpu_percent(cpu.fold(0.0, f64::max)),
                avg_rss_bytes: rss.clone().sum::<u64>() / count as u64,
                max_rss_bytes: rss.max().unwrap_or(0),
                io_read_bytes: members.iter().map(|sample| sample.io_read).sum(),
                io_write_bytes: members.iter().map(|sample| sample.io_write).sum(),
            }
        })
        .collect()
}

fn top_processes(samples: &[&HistorySample]) -> Vec<ResourceTopProcess> {
    let mut totals: HashMap<&str, (ResourceTopProcess, f64)> = HashMap::new();
    for sample in samples {
        for process in &sample.processes {
            let (top, cpu_ms) = totals
                .entry(&process.identity_key)
                .or_insert_with(|| (top_entry(process), 0.0));
            *cpu_ms += process.cpu_percent / 100.0 * sample.interval_ms as f64;
            top.avg_cpu_percent += process.cpu_percent;
            top.peak_rss_bytes = top.peak_rss_bytes.max(process.rss_bytes);
            top.io_read_bytes += process.io_read;
            top.io_write_bytes += process.io_write;
        }
    }
    let mut ranked: Vec<(f64, ResourceTopProcess)> = totals
        .into_values()
        .map(|(mut top, cpu_ms)| {
            top.avg_cpu_percent =
                normalize_cpu_percent(top.avg_cpu_percent / samples.len().max(1) as f64);
            let io = (top.io_read_bytes + top.io_write_bytes) as f64 / 1024.0;
            (cpu_ms + io, top)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.pid.cmp(&b.1.pid)));
    ranked
        .into_iter()
        .take(TOP_PROCESSES)
        .map(|(_, top)| top)
        .collect()
}

fn top_entry(process: &HistoryProcess) -> ResourceTopProcess {
    ResourceTopProcess {
        identity_key: process.identity_key.clone(),
        pid: process.pid,
        name: process.name.clone(),
        category: process.category,
        harness_group: process.harness_group.clone(),
        avg_cpu_percent: 0.0,
        peak_rss_bytes: 0,
        io_read_bytes: 0,
        io_write_bytes: 0,
    }
}

#[cfg(test)]
mod tests;
