import { invokeNative } from "../../../ports/nativeInvoke";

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

export const getResourceTelemetrySnapshot = () =>
  invokeNative<ResourceSnapshot>("get_resource_telemetry_snapshot");

export const getResourceTelemetryHistory = (windowMs: number) =>
  invokeNative<ResourceHistoryResponse>("get_resource_telemetry_history", {
    windowMs,
  });

export const setResourceMonitorActive = (active: boolean) =>
  invokeNative<unknown>("set_resource_monitor_active", { active });
