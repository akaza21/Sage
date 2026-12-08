import type { ProjectRepositoryStatus } from "../domain/repository";
import { isTauriRuntime } from "../ports/desktopRuntime";
import { recordLoadingTrace } from "../ports/workbenchNativePort";
import { perfDiagnosticsHooks } from "../shared/state/featureAdapters";
import {
  registerLoadingTraceSink,
  type LoadingTraceEvent,
} from "../ui/LazyModuleBoundary";

export type { LoadingTraceEvent };

const MAX_PERF_SAMPLES = 32;

export interface LongTaskSample {
  durationMs: number;
  startTime: number;
  name: string;
}

export interface PerfDiagnosticsSnapshot {
  gitStatusCount: number;
  gitStatusLatestMs: number | null;
  gitStatusP50Ms: number | null;
  gitStatusP95Ms: number | null;
  gitStatusSamples: readonly GitStatusSample[];
  longTaskSupported: boolean;
  longTaskCount: number;
  longTaskMaxMs: number;
  longTaskP95Ms: number | null;
  longTaskSamples: readonly LongTaskSample[];
  loadingTraceCount: number;
  loadingTraceMaxMs: number;
  loadingTraceSamples: readonly LoadingTraceEvent[];
}

export interface GitStatusSample {
  elapsedMs: number;
  roots: readonly { rootId: string; elapsedMs: number }[];
  at: number;
}

export const perfDiagnosticsData = {
  gitStatusSamples: [] as GitStatusSample[],
  gitStatusCount: 0,
  loadingTraceSamples: [] as LoadingTraceEvent[],
  loadingTraceCount: 0,
  listeners: new Set<() => void>(),
};

export function notifyPerfDiagnostics(): void {
  for (const listener of perfDiagnosticsData.listeners) listener();
}

export function pushBounded<T>(list: T[], item: T): void {
  if (list.push(item) > MAX_PERF_SAMPLES) list.shift();
}

function recordGitStatusElapsed(status: ProjectRepositoryStatus): void {
  if (!Number.isFinite(status.elapsedMs)) return;
  perfDiagnosticsData.gitStatusCount += 1;
  pushBounded(perfDiagnosticsData.gitStatusSamples, {
    elapsedMs: status.elapsedMs,
    roots: status.roots.map((root) => ({
      rootId: root.rootId,
      elapsedMs: root.elapsedMs,
    })),
    at: Date.now(),
  });
  notifyPerfDiagnostics();
}

perfDiagnosticsHooks.recordGitStatusElapsed = recordGitStatusElapsed;

registerLoadingTraceSink((event) => {
  perfDiagnosticsData.loadingTraceCount += 1;
  pushBounded(perfDiagnosticsData.loadingTraceSamples, event);
  notifyPerfDiagnostics();
  if (isTauriRuntime()) void recordLoadingTrace(event).catch(() => {});
});
