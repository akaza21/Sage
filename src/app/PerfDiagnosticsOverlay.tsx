import type { PerfDiagnosticsSource } from "./perfDiagnosticsStore";

const ASIDE_STYLE =
  "position:fixed;right:12px;bottom:12px;z-index:9999;width:300px;max-width:calc(100vw - 24px);padding:10px 12px;border-radius:8px;border:1px solid var(--border-subtle,rgba(128,128,128,.35));background:var(--bg-elevated,var(--surface-bg,#18181b));color:var(--fg-primary,var(--text-primary,#f4f4f5));font-family:var(--font-mono,ui-monospace,monospace);font-size:11px;line-height:1.45;box-shadow:0 8px 24px rgba(0,0,0,.3)";

const formatMs = (v: number | null) => (v === null ? "—" : `${v} ms`);

export function mountPerfDiagnosticsPanel(
  onClose: () => void,
  source: PerfDiagnosticsSource,
): () => void {
  const host = document.createElement("div");
  host.dataset.perfDiagnosticsHost = "true";
  const aside = document.createElement("aside");
  aside.setAttribute("role", "region");
  aside.setAttribute("aria-label", "Performance diagnostics");
  aside.dataset.perfDiagnosticsOverlay = "true";
  aside.style.cssText = ASIDE_STYLE;

  const head = document.createElement("div");
  head.style.cssText =
    "display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;font-weight:600";
  const title = document.createElement("span");
  title.textContent = "Sage Perf Diagnostics";
  const close = document.createElement("button");
  close.type = "button";
  close.setAttribute("aria-label", "Close performance diagnostics");
  close.textContent = "Close";
  close.style.cssText =
    "background:transparent;border:none;color:inherit;cursor:pointer;padding:2px 4px;font-size:11px";
  close.addEventListener("click", onClose);
  head.append(title, close);

  const gitRow = document.createElement("div");
  const rootsRow = document.createElement("div");
  rootsRow.style.cssText = "opacity:.8;margin-top:2px";
  const taskRow = document.createElement("div");
  taskRow.style.marginTop = "6px";
  aside.append(head, gitRow, rootsRow, taskRow);
  host.append(aside);

  const render = () => {
    const s = source.read();
    gitRow.textContent = `Git status (${s.gitStatusCount} refreshes): last ${formatMs(s.gitStatusLatestMs)} · p50 ${formatMs(s.gitStatusP50Ms)} · p95 ${formatMs(s.gitStatusP95Ms)}`;
    const roots = s.gitStatusSamples.at(-1)?.roots ?? [];
    rootsRow.hidden = roots.length === 0;
    rootsRow.textContent = roots.length
      ? `Roots: ${roots
          .slice(0, 4)
          .map((r) => `${r.rootId}:${r.elapsedMs}ms`)
          .join(", ")}`
      : "";
    taskRow.textContent = `Long tasks (>50ms): ${
      s.longTaskSupported
        ? `${s.longTaskCount} total · max ${s.longTaskMaxMs} ms · p95 ${formatMs(s.longTaskP95Ms)}`
        : "unsupported"
    }`;
  };

  render();
  document.body.appendChild(host);
  const unsubscribe = source.subscribe(render);
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === "Escape") onClose();
  };
  window.addEventListener("keydown", onKeyDown);
  return () => {
    unsubscribe();
    window.removeEventListener("keydown", onKeyDown);
    host.remove();
  };
}
