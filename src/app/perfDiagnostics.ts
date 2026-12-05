import type { ProjectRepositoryStatus } from "../domain/repository";

const MAX_SAMPLES = 32;
const STORAGE_FLAG = "sage:perf-overlay";

export interface GitStatusSample {
  elapsedMs: number;
  roots: readonly { rootId: string; elapsedMs: number }[];
  at: number;
}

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

const gitStatusSamples: GitStatusSample[] = [];
const longTaskSamples: LongTaskSample[] = [];
let gitStatusCount = 0;
let longTaskCount = 0;
let longTaskMaxMs = 0;
let observerStarted = false;
let longTaskSupported = false;
const listeners = new Set<() => void>();

function notify() {
  for (const listener of listeners) listener();
}

function percentile(values: readonly number[], p: number): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil((p / 100) * sorted.length) - 1),
  );
  return Math.round(sorted[index]! * 10) / 10;
}

export function recordGitStatusElapsed(status: ProjectRepositoryStatus): void {
  if (!Number.isFinite(status.elapsedMs)) return;
  gitStatusCount += 1;
  gitStatusSamples.push({
    elapsedMs: status.elapsedMs,
    roots: status.roots.map((root) => ({
      rootId: root.rootId,
      elapsedMs: root.elapsedMs,
    })),
    at: Date.now(),
  });
  if (gitStatusSamples.length > MAX_SAMPLES) {
    gitStatusSamples.splice(0, gitStatusSamples.length - MAX_SAMPLES);
  }
  notify();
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
        if (longTaskSamples.length > MAX_SAMPLES) {
          longTaskSamples.splice(0, longTaskSamples.length - MAX_SAMPLES);
        }
      }
      if (listeners.size > 0) notify();
    });
    observer.observe({ type: "longtask", buffered: true });
  } catch {
    longTaskSupported = false;
  }
}

export function getPerfDiagnosticsSnapshot(): PerfDiagnosticsSnapshot {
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
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function resetPerfDiagnosticsForTest(): void {
  gitStatusSamples.length = 0;
  longTaskSamples.length = 0;
  gitStatusCount = 0;
  longTaskCount = 0;
  longTaskMaxMs = 0;
  notify();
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
  const [{ createElement }, { createRoot }, { PerfDiagnosticsPanel }] =
    await Promise.all([
      import("react"),
      import("react-dom/client"),
      import("./PerfDiagnosticsOverlay"),
    ]);
  if (!overlayMounted) return false;
  const host = document.createElement("div");
  host.dataset.perfDiagnosticsHost = "true";
  document.body.appendChild(host);
  const root = createRoot(host);
  root.render(
    createElement(PerfDiagnosticsPanel, {
      onClose: () => {
        void togglePerfDiagnosticsOverlay(false);
      },
    }),
  );
  unmountOverlay = () => {
    root.unmount();
    host.remove();
  };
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
