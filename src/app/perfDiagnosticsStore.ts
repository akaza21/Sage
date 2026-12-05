import type { ProjectRepositoryStatus } from "../domain/repository";

export const MAX_PERF_SAMPLES = 32;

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

export function recordGitStatusElapsed(status: ProjectRepositoryStatus): void {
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
