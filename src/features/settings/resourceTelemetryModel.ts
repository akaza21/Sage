export type IoSemantics = "storage" | "all-io" | "unavailable";

export type ProcessCategory =
  | "app"
  | "harness"
  | "terminal"
  | "app-child"
  | "webview-main"
  | "webview-renderer"
  | "webview-gpu"
  | "webview-utility";

export interface ResourceProcessSample {
  identityKey: string;
  pid: number;
  parentPid: number | null;
  depth: number;
  startTimeMs: number;
  name: string;
  command: string;
  category: ProcessCategory;
  harnessGroup: string | null;
  cpuPercent: number;
  cpuTimeMs: number;
  rssBytes: number;
  ioReadBytesPerSecond: number;
  ioWriteBytesPerSecond: number;
  ioReadBytesTotal: number;
  ioWriteBytesTotal: number;
}

export interface ResourceAggregate {
  processCount: number;
  currentCpuPercent: number;
  observedCpuTimeMs: number;
  currentRssBytes: number;
  peakRssBytes: number;
  ioReadBytesPerSecond: number;
  ioWriteBytesPerSecond: number;
  ioReadBytesTotal: number;
  ioWriteBytesTotal: number;
  processStarts: number;
  processExits: number;
}

export interface ResourceSnapshot {
  sampledAtMs: number;
  samplingIntervalMs: number;
  active: boolean;
  ioSemantics: IoSemantics;
  collectionDurationMicros: number;
  scannedProcessCount: number;
  retainedProcessCount: number;
  all: ResourceAggregate;
  appAndAgents: ResourceAggregate;
  harnesses: ResourceAggregate;
  webview: ResourceAggregate;
  processes: ResourceProcessSample[];
}

export interface ResourceHistoryBucket {
  bucketStartMs: number;
  bucketEndMs: number;
  sampleCount: number;
  avgCpuPercent: number;
  maxCpuPercent: number;
  avgRssBytes: number;
  maxRssBytes: number;
  ioReadBytes: number;
  ioWriteBytes: number;
}

interface ResourceTopProcess {
  identityKey: string;
  pid: number;
  name: string;
  category: ProcessCategory;
  harnessGroup: string | null;
  avgCpuPercent: number;
  peakRssBytes: number;
  ioReadBytes: number;
  ioWriteBytes: number;
}

export interface ResourceHistoryResponse {
  windowMs: number;
  bucketMs: number;
  buckets: ResourceHistoryBucket[];
  topProcesses: ResourceTopProcess[];
}

export const SAMPLE_INTERVAL_MS = 2_000;

export const HISTORY_WINDOWS = [
  { windowMs: 300_000, label: "5m" },
  { windowMs: 900_000, label: "15m" },
  { windowMs: 1_800_000, label: "30m" },
  { windowMs: 3_600_000, label: "1h" },
] as const;

const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

export function formatBytes(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0 B";
  let amount = value;
  let index = 0;
  while (amount >= 1024 && index < BYTE_UNITS.length - 1) {
    amount /= 1024;
    index += 1;
  }
  const decimals = index === 0 ? 0 : amount >= 100 ? 0 : 1;
  return `${amount.toFixed(decimals)} ${BYTE_UNITS[index]}`;
}

export function formatRate(value: number): string {
  return `${formatBytes(value)}/s`;
}

export function formatCpuTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0s";
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(secs < 10 ? 1 : 0)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  if (mins < 60) return rem > 0 ? `${mins}m ${rem}s` : `${mins}m`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins > 0 ? `${hours}h ${remMins}m` : `${hours}h`;
}

export function formatDurationMicros(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0 µs";
  if (value < 1_000) return `${Math.round(value)} µs`;
  if (value < 1_000_000) {
    return `${(value / 1_000).toFixed(1).replace(/\.0$/, "")} ms`;
  }
  return `${(value / 1_000_000).toFixed(2).replace(/\.0+$/, "")} s`;
}

export function formatRelativeAge(sampledAtMs: number, nowMs: number): string {
  const diffSecs = Math.max(0, Math.floor((nowMs - sampledAtMs) / 1000));
  if (diffSecs < 2) return "Updated just now";
  if (diffSecs < 60) return `Updated ${diffSecs}s ago`;
  return `Updated ${Math.floor(diffSecs / 60)}m ago`;
}

export function categoryLabel(
  category: ProcessCategory,
  harnessGroup?: string | null,
): string {
  if (category === "harness") {
    return harnessGroup ? `Harness · ${harnessGroup}` : "Harness";
  }
  switch (category) {
    case "app":
      return "Sage";
    case "terminal":
      return "Terminal";
    case "app-child":
      return harnessGroup ? `Child · ${harnessGroup}` : "Child";
    case "webview-main":
      return "WebView";
    case "webview-renderer":
      return "Renderer";
    case "webview-gpu":
      return "GPU";
    case "webview-utility":
      return "Utility";
  }
}

export function categoryTone(
  category: ProcessCategory,
): "app" | "harness" | "webview" | "child" {
  if (category === "app") return "app";
  if (category === "harness") return "harness";
  if (category.startsWith("webview-")) return "webview";
  return "child";
}

export function ioSemanticsLabel(semantics: IoSemantics): string {
  if (semantics === "all-io") return "All I/O bytes";
  if (semantics === "storage") return "Storage bytes";
  return "Unavailable";
}

export function processHasChildren(
  processes: readonly ResourceProcessSample[],
): Set<string> {
  const parents = new Set<string>();
  for (let index = 0; index < processes.length - 1; index += 1) {
    if (processes[index + 1].depth > processes[index].depth) {
      parents.add(processes[index].identityKey);
    }
  }
  return parents;
}

export function visibleProcesses(
  processes: readonly ResourceProcessSample[],
  collapsed: ReadonlySet<string>,
): ResourceProcessSample[] {
  const visible: ResourceProcessSample[] = [];
  let hiddenAboveDepth: number | null = null;
  for (const proc of processes) {
    if (hiddenAboveDepth !== null) {
      if (proc.depth > hiddenAboveDepth) continue;
      hiddenAboveDepth = null;
    }
    visible.push(proc);
    if (collapsed.has(proc.identityKey)) {
      hiddenAboveDepth = proc.depth;
    }
  }
  return visible;
}

export function cpuScaleMax(buckets: readonly ResourceHistoryBucket[]): number {
  const peak = Math.max(0, ...buckets.map((bucket) => bucket.avgCpuPercent));
  if (peak <= 10) return 10;
  if (peak <= 25) return 25;
  if (peak <= 50) return 50;
  if (peak <= 100) return 100;
  return Math.ceil(peak / 50) * 50;
}

export function chartBarHeight(
  value: number,
  max: number,
  minVisiblePercent: number,
): number {
  if (!Number.isFinite(value) || value <= 0 || max <= 0) return 0;
  return Math.min(100, Math.max(minVisiblePercent, (value / max) * 100));
}
