import type { PerfDiagnosticsSnapshot } from "./perfDiagnosticsStore";

const formatMs = (v: number | null) => (v === null ? "—" : `${v} ms`);

const el = <K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string) => {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  return node;
};

export function mountPerfDiagnosticsPanel(
  onClose: () => void,
  read: () => PerfDiagnosticsSnapshot,
  subscribe: (listener: () => void) => () => void,
): () => void {
  const host = el("div");
  host.dataset.perfDiagnosticsHost = "true";
  const aside = el("aside", "perf-diag");
  aside.setAttribute("role", "region");
  aside.setAttribute("aria-label", "Performance diagnostics");
  aside.dataset.perfDiagnosticsOverlay = "true";

  const head = el("div", "perf-diag__head");
  const title = el("span");
  title.textContent = "Sage Perf Diagnostics";
  const close = el("button", "perf-diag__close");
  close.type = "button";
  close.setAttribute("aria-label", "Close performance diagnostics");
  close.textContent = "Close";
  close.addEventListener("click", onClose);
  head.append(title, close);

  const [gitRow, rootsRow, taskRow, loadRow, loadDetailRow] = [
    "",
    "perf-diag__sub",
    "perf-diag__row",
    "perf-diag__row",
    "perf-diag__sub",
  ].map((cls) => el("div", cls));
  aside.append(head, gitRow, rootsRow, taskRow, loadRow, loadDetailRow);
  host.append(aside);

  const render = () => {
    const s = read();
    gitRow.textContent = `Git status (${s.gitStatusCount} refreshes): last ${formatMs(s.gitStatusLatestMs)} · p50 ${formatMs(s.gitStatusP50Ms)} · p95 ${formatMs(s.gitStatusP95Ms)}`;
    const roots = s.gitStatusSamples.at(-1)?.roots ?? [];
    rootsRow.hidden = !roots.length;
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
    loadRow.textContent = `Loading states: ${s.loadingTraceCount} · max ${s.loadingTraceMaxMs} ms`;
    const recentLoads = s.loadingTraceSamples.slice(-3);
    loadDetailRow.hidden = !recentLoads.length;
    loadDetailRow.textContent = recentLoads
      .map((e) => `${e.surface}(${e.trigger}:${e.visibleMs}ms)`)
      .join(", ");
  };

  render();
  document.body.appendChild(host);
  const unsubscribe = subscribe(render);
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
