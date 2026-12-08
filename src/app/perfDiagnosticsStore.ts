import type { ProjectRepositoryStatus } from "../domain/repository";
import { perfDiagnosticsHooks } from "../shared/state/featureAdapters";

export const MAX_PERF_SAMPLES = 32;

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
}

/** How the overlay reads the samples without importing its own loader. */
export interface PerfDiagnosticsSource {
  read: () => PerfDiagnosticsSnapshot;
  subscribe: (listener: () => void) => () => void;
}

export interface GitStatusSample {
  elapsedMs: number;
  roots: readonly { rootId: string; elapsedMs: number }[];
  at: number;
}

export const perfDiagnosticsData = {
  gitStatusSamples: [] as GitStatusSample[],
  gitStatusCount: 0,
  listeners: new Set<() => void>(),
};

export function notifyPerfDiagnostics(): void {
  for (const listener of perfDiagnosticsData.listeners) listener();
}

function recordGitStatusElapsed(status: ProjectRepositoryStatus): void {
  if (!Number.isFinite(status.elapsedMs)) return;
  perfDiagnosticsData.gitStatusCount += 1;
  perfDiagnosticsData.gitStatusSamples.push({
    elapsedMs: status.elapsedMs,
    roots: status.roots.map((root) => ({
      rootId: root.rootId,
      elapsedMs: root.elapsedMs,
    })),
    at: Date.now(),
  });
  if (perfDiagnosticsData.gitStatusSamples.length > MAX_PERF_SAMPLES) {
    perfDiagnosticsData.gitStatusSamples.splice(
      0,
      perfDiagnosticsData.gitStatusSamples.length - MAX_PERF_SAMPLES,
    );
  }
  notifyPerfDiagnostics();
}

perfDiagnosticsHooks.recordGitStatusElapsed = recordGitStatusElapsed;
