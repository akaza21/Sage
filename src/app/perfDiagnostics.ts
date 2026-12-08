import {
  MAX_PERF_SAMPLES,
  notifyPerfDiagnostics,
  perfDiagnosticsData,
  type LongTaskSample,
  type PerfDiagnosticsSnapshot,
} from "./perfDiagnosticsStore";
import { mountPerfDiagnosticsPanel } from "./PerfDiagnosticsOverlay";

const longTaskSamples: LongTaskSample[] = [];
let longTaskCount = 0;
let longTaskMaxMs = 0;
let observerStarted = false;
let longTaskSupported = false;
let unmountOverlay: (() => void) | null = null;

const round1 = (n: number) => Math.round(n * 10) / 10;

function percentile(values: readonly number[], p: number): number | null {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  return round1(
    sorted[
      Math.min(
        sorted.length - 1,
        Math.max(0, Math.ceil((p / 100) * sorted.length) - 1),
      )
    ]!,
  );
}

function ensureLongTaskObserver(): void {
  if (observerStarted || typeof PerformanceObserver === "undefined") return;
  observerStarted = true;
  if (!(PerformanceObserver.supportedEntryTypes ?? []).includes("longtask")) {
    longTaskSupported = false;
    return;
  }
  longTaskSupported = true;
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        longTaskCount += 1;
        if (e.duration > longTaskMaxMs) longTaskMaxMs = e.duration;
        longTaskSamples.push({
          durationMs: round1(e.duration),
          startTime: Math.round(e.startTime),
          name: e.name || "self",
        });
        if (longTaskSamples.length > MAX_PERF_SAMPLES)
          longTaskSamples.splice(0, longTaskSamples.length - MAX_PERF_SAMPLES);
      }
      if (perfDiagnosticsData.listeners.size) notifyPerfDiagnostics();
    }).observe({ type: "longtask", buffered: true });
  } catch {
    longTaskSupported = false;
  }
}

function getPerfDiagnosticsSnapshot(): PerfDiagnosticsSnapshot {
  const { gitStatusSamples, gitStatusCount } = perfDiagnosticsData;
  const git = gitStatusSamples.map((s) => s.elapsedMs);
  const task = longTaskSamples.map((s) => s.durationMs);
  return {
    gitStatusCount,
    gitStatusLatestMs: gitStatusSamples.at(-1)?.elapsedMs ?? null,
    gitStatusP50Ms: percentile(git, 50),
    gitStatusP95Ms: percentile(git, 95),
    gitStatusSamples: [...gitStatusSamples],
    longTaskSupported,
    longTaskCount,
    longTaskMaxMs: round1(longTaskMaxMs),
    longTaskP95Ms: percentile(task, 95),
    longTaskSamples: [...longTaskSamples],
  };
}

function subscribePerfDiagnostics(listener: () => void): () => void {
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

export async function togglePerfDiagnosticsOverlay(
  force?: boolean,
): Promise<boolean> {
  const open = unmountOverlay !== null;
  const next = force ?? !open;
  if (next === open) return open;
  if (!next) {
    unmountOverlay?.();
    unmountOverlay = null;
    return false;
  }
  ensureLongTaskObserver();
  unmountOverlay = mountPerfDiagnosticsPanel(
    () => void togglePerfDiagnosticsOverlay(false),
    { read: getPerfDiagnosticsSnapshot, subscribe: subscribePerfDiagnostics },
  );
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
  const onKeyDown = (e: KeyboardEvent) => {
    if (
      (e.ctrlKey || e.metaKey) &&
      e.shiftKey &&
      e.altKey &&
      e.key.toLowerCase() === "d"
    ) {
      e.preventDefault();
      void togglePerfDiagnosticsOverlay();
    }
  };
  window.addEventListener("keydown", onKeyDown);
  try {
    if (localStorage.getItem("sage:perf-overlay") === "1")
      void togglePerfDiagnosticsOverlay(true);
  } catch {
    // Ignore storage access failures.
  }
  return () => {
    window.removeEventListener("keydown", onKeyDown);
    void togglePerfDiagnosticsOverlay(false);
  };
}
