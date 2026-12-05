import {
  MAX_PERF_SAMPLES,
  notifyPerfDiagnostics,
  perfDiagnosticsData,
  recordGitStatusElapsed,
  type GitStatusSample,
} from "./perfDiagnosticsStore";

export { recordGitStatusElapsed, type GitStatusSample };

const STORAGE_FLAG = "sage:perf-overlay";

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

const longTaskSamples: LongTaskSample[] = [];
let longTaskCount = 0;
let longTaskMaxMs = 0;
let observerStarted = false;
let longTaskSupported = false;

function percentile(values: readonly number[], p: number): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil((p / 100) * sorted.length) - 1),
  );
  return Math.round(sorted[index]! * 10) / 10;
}

export function ensureLongTaskObserver(): void {
  if (observerStarted || typeof PerformanceObserver === "undefined") return;
  observerStarted = true;
  const supported = PerformanceObserver.supportedEntryTypes ?? [];
  if (!supported.includes("longtask")) {
    longTaskSupported = false;
    return;
  }
  longTaskSupported = true;
  try {
    const observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) {
        longTaskCount += 1;
        if (entry.duration > longTaskMaxMs) longTaskMaxMs = entry.duration;
        longTaskSamples.push({
          durationMs: Math.round(entry.duration * 10) / 10,
          startTime: Math.round(entry.startTime),
          name: entry.name || "self",
        });
        if (longTaskSamples.length > MAX_PERF_SAMPLES) {
          longTaskSamples.splice(0, longTaskSamples.length - MAX_PERF_SAMPLES);
        }
      }
      if (perfDiagnosticsData.listeners.size > 0) notifyPerfDiagnostics();
    });
    observer.observe({ type: "longtask", buffered: true });
  } catch {
    longTaskSupported = false;
  }
}

export function getPerfDiagnosticsSnapshot(): PerfDiagnosticsSnapshot {
  const { gitStatusSamples, gitStatusCount } = perfDiagnosticsData;
  const gitValues = gitStatusSamples.map((sample) => sample.elapsedMs);
  const taskValues = longTaskSamples.map((sample) => sample.durationMs);
  return {
    gitStatusCount,
    gitStatusLatestMs: gitStatusSamples.at(-1)?.elapsedMs ?? null,
    gitStatusP50Ms: percentile(gitValues, 50),
    gitStatusP95Ms: percentile(gitValues, 95),
    gitStatusSamples: [...gitStatusSamples],
    longTaskSupported,
    longTaskCount,
    longTaskMaxMs: Math.round(longTaskMaxMs * 10) / 10,
    longTaskP95Ms: percentile(taskValues, 95),
    longTaskSamples: [...longTaskSamples],
  };
}

export function subscribePerfDiagnostics(listener: () => void): () => void {
  ensureLongTaskObserver();
  perfDiagnosticsData.listeners.add(listener);
  return () => {
    perfDiagnosticsData.listeners.delete(listener);
  };
}

export function resetPerfDiagnosticsForTest(): void {
  perfDiagnosticsData.gitStatusSamples.length = 0;
  longTaskSamples.length = 0;
  perfDiagnosticsData.gitStatusCount = 0;
  longTaskCount = 0;
  longTaskMaxMs = 0;
  notifyPerfDiagnostics();
}

let overlayMounted = false;
let unmountOverlay: (() => void) | null = null;

export async function togglePerfDiagnosticsOverlay(
  force?: boolean,
): Promise<boolean> {
  const next = force ?? !overlayMounted;
  if (next === overlayMounted) return overlayMounted;
  if (!next) {
    unmountOverlay?.();
    unmountOverlay = null;
    overlayMounted = false;
    return false;
  }
  overlayMounted = true;
  ensureLongTaskObserver();
  const { mountPerfDiagnosticsPanel } =
    await import("./PerfDiagnosticsOverlay");
  if (!overlayMounted) return false;
  unmountOverlay = mountPerfDiagnosticsPanel(() => {
    void togglePerfDiagnosticsOverlay(false);
  });
  return true;
}

export function installPerfDiagnosticsShortcut(): () => void {
  ensureLongTaskObserver();
  const win = window as Window & {
    __sagePerfDiagnostics?: () => PerfDiagnosticsSnapshot;
    __sageTogglePerfOverlay?: (force?: boolean) => Promise<boolean>;
  };
  win.__sagePerfDiagnostics = getPerfDiagnosticsSnapshot;
  win.__sageTogglePerfOverlay = togglePerfDiagnosticsOverlay;

  const onKeyDown = (event: KeyboardEvent) => {
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.altKey &&
      event.key.toLowerCase() === "d"
    ) {
      event.preventDefault();
      void togglePerfDiagnosticsOverlay();
    }
  };
  window.addEventListener("keydown", onKeyDown);
  try {
    if (localStorage.getItem(STORAGE_FLAG) === "1") {
      void togglePerfDiagnosticsOverlay(true);
    }
  } catch {
    // Ignore storage access failures.
  }
  return () => {
    window.removeEventListener("keydown", onKeyDown);
    void togglePerfDiagnosticsOverlay(false);
  };
}
