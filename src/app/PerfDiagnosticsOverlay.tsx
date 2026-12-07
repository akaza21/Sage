import { createElement, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";

import type {
  PerfDiagnosticsSnapshot,
  PerfDiagnosticsSource,
} from "./perfDiagnosticsStore";

export function mountPerfDiagnosticsPanel(
  onClose: () => void,
  source: PerfDiagnosticsSource,
): () => void {
  const host = document.createElement("div");
  host.dataset.perfDiagnosticsHost = "true";
  document.body.appendChild(host);
  const root = createRoot(host);
  root.render(createElement(PerfDiagnosticsPanel, { onClose, source }));
  return () => {
    root.unmount();
    host.remove();
  };
}

function formatMs(value: number | null): string {
  return value === null ? "—" : `${value} ms`;
}

export function PerfDiagnosticsPanel({
  onClose,
  source,
}: {
  onClose: () => void;
  source: PerfDiagnosticsSource;
}) {
  const [snapshot, setSnapshot] = useState<PerfDiagnosticsSnapshot>(() =>
    source.read(),
  );

  useEffect(() => {
    const sync = () => setSnapshot(source.read());
    const unsubscribe = source.subscribe(sync);
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      unsubscribe();
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [onClose, source]);

  const latestRoots = snapshot.gitStatusSamples.at(-1)?.roots ?? [];

  return (
    <aside
      role="region"
      aria-label="Performance diagnostics"
      data-perf-diagnostics-overlay="true"
      style={{
        position: "fixed",
        right: 12,
        bottom: 12,
        zIndex: 9999,
        width: 300,
        maxWidth: "calc(100vw - 24px)",
        padding: "10px 12px",
        borderRadius: 8,
        border: "1px solid var(--border-subtle, rgba(128,128,128,0.35))",
        background: "var(--bg-elevated, var(--surface-bg, #18181b))",
        color: "var(--fg-primary, var(--text-primary, #f4f4f5))",
        fontFamily: "var(--font-mono, ui-monospace, monospace)",
        fontSize: 11,
        lineHeight: 1.45,
        boxShadow: "0 8px 24px rgba(0, 0, 0, 0.3)",
      }}
    >
      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          marginBottom: 6,
          fontWeight: 600,
        }}
      >
        <span>Sage Perf Diagnostics</span>
        <button
          type="button"
          aria-label="Close performance diagnostics"
          onClick={onClose}
          style={{
            background: "transparent",
            border: "none",
            color: "inherit",
            cursor: "pointer",
            padding: "2px 4px",
            fontSize: 11,
          }}
        >
          Close
        </button>
      </div>
      <div>
        <strong>Git status</strong> ({snapshot.gitStatusCount} refreshes): last{" "}
        {formatMs(snapshot.gitStatusLatestMs)} · p50{" "}
        {formatMs(snapshot.gitStatusP50Ms)} · p95{" "}
        {formatMs(snapshot.gitStatusP95Ms)}
      </div>
      {latestRoots.length > 0 ? (
        <div style={{ opacity: 0.8, marginTop: 2 }}>
          Roots:{" "}
          {latestRoots
            .slice(0, 4)
            .map((root) => `${root.rootId}:${root.elapsedMs}ms`)
            .join(", ")}
        </div>
      ) : null}
      <div style={{ marginTop: 6 }}>
        <strong>Long tasks (&gt;50ms)</strong>:{" "}
        {snapshot.longTaskSupported
          ? `${snapshot.longTaskCount} total · max ${snapshot.longTaskMaxMs} ms · p95 ${formatMs(snapshot.longTaskP95Ms)}`
          : "unsupported"}
      </div>
    </aside>
  );
}
